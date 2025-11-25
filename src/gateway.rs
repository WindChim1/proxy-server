use async_trait::async_trait;
use pingora::{
    Error,
    ErrorType::HTTPStatus,
    http::ResponseHeader,
    prelude::HttpPeer,
    proxy::{ProxyHttp, Session},
};

use std::sync::Arc;
use tokio::sync::RwLock;

use crate::{
    config::{ProjectConfig, RootConfig, RouteConfig},
    host_util::{is_safe, parse_full_addr},
};

// --- 2. 代理逻辑 ---
pub struct MyGateway {
    pub config: Arc<RwLock<RootConfig>>,
}
impl MyGateway {
    pub fn new(config: RootConfig) -> Self {
        MyGateway {
            config: Arc::new(RwLock::new(config)),
        }
    }
}

pub struct GatewayContext {
    matched_project: Option<ProjectConfig>,
    matched_route: Option<RouteConfig>,
    allowed_origin: Option<String>,
}

#[async_trait]
impl ProxyHttp for MyGateway {
    type CTX = GatewayContext;

    fn new_ctx(&self) -> Self::CTX {
        GatewayContext {
            matched_project: None,
            matched_route: None,
            allowed_origin: None, // 初始化为空
        }
    }

    async fn upstream_peer(
        &self,
        _session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> pingora::Result<Box<HttpPeer>> {
        if let Some(route) = &ctx.matched_route {
            // 这里的 peer 构造根据实际情况可能需要 TLS 配置
            let addr = route.upstream.as_str(); // 这里的 peer 构造根据实际情况可能需要 TLS 配置
            //TODO: 错误处理
            let (pase, _) = parse_full_addr(addr).unwrap();
            let (addr, tls, sign) = if is_safe(addr) {
                let addr = format!("{}:443", pase);
                (addr, true, pase)
            } else {
                let addr = format!("{}:80", pase);
                (addr, false, "".to_string())
            };
            println!(
                "Upstream Peer -> Address: {}, TLS: {}, SNI: {}",
                addr, tls, sign
            );
            let peer = Box::new(HttpPeer::new(addr, tls, sign));
            Ok(peer)
        } else {
            Err(Error::explain(HTTPStatus(500), "Route logic failed"))
        }
    }

    async fn request_filter(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> pingora::Result<bool> {
        // 1. 获取只读配置锁
        let config = self.config.read().await;
        let req_header = session.req_header();

        // 2. 安全获取 Host (兼容 "localhost:6188" 和 "example.com")
        let host_with_port = req_header
            .headers
            .get("Host")
            .and_then(|h| h.to_str().ok())
            .unwrap_or(""); // 如果获取失败，默认为空，不崩溃

        println!(
            "Request -> Host: [{}], Method: [{}], Path: [{}]",
            host_with_port,
            req_header.method,
            req_header.uri.path()
        );

        // 3. 匹配项目 (Project)
        // 这里的 domain 应该是你的配置项，例如 "127.0.0.1:6188"
        let project = config.projects.iter().find(|p| p.domain == host_with_port);

        if let Some(p) = project {
            // 存入上下文，供后续使用
            ctx.matched_project = Some(p.clone());

            // === 4. CORS 逻辑 (Origin 检查) ===

            // 安全尝试获取 Origin 头 (可能没有，比如 curl 请求)
            let origin_opt = req_header
                .headers
                .get("Origin")
                .and_then(|h| h.to_str().ok());

            let mut is_origin_allowed = false;

            if let Some(origin_str) = origin_opt {
                // 检查是否在白名单中
                if p.frontend_origins
                    .iter()
                    .any(|allowed| allowed == origin_str)
                {
                    is_origin_allowed = true;
                    // 记录下来，给 response_filter 加头用
                    ctx.allowed_origin = Some(origin_str.to_string());
                    println!("CORS Check -> Allowed ✅: {}", origin_str);
                } else {
                    println!("CORS Check -> Denied ❌: {} (Not in whitelist)", origin_str);
                }
            }

            // === 5. 处理 OPTIONS 预检请求 (立刻拦截) ===
            if req_header.method == http::Method::OPTIONS {
                if is_origin_allowed {
                    // A. 允许的情况：返回 204 No Content
                    // 安全解包：因为 is_origin_allowed 为 true，origin_opt 必有值
                    let origin_str = origin_opt.unwrap_or("*");

                    let mut resp = ResponseHeader::build(204, None)?;

                    resp.insert_header("Access-Control-Allow-Origin", origin_str)?;
                    resp.insert_header(
                        "Access-Control-Allow-Methods",
                        "GET, POST, PUT, DELETE, PATCH, OPTIONS",
                    )?;
                    resp.insert_header(
                        "Access-Control-Allow-Headers",
                        "Content-Type, Authorization, X-Requested-With, X-My-Custom-Header",
                    )?;
                    resp.insert_header("Access-Control-Allow-Credentials", "true")?;
                    resp.insert_header("Access-Control-Max-Age", "86400")?; // 缓存预检结果 24 小时

                    session.write_response_header(Box::new(resp), true).await?;
                    return Ok(true); // 返回 true 表示请求处理结束，不要转发给后端
                } else {
                    // B. 不允许的情况：返回 403 Forbidden
                    println!("Blocking unauthorized OPTIONS request.");
                    session.respond_error(403).await?;
                    return Ok(true); // 拦截
                }
            }

            // === 6. 路由匹配 (Route Matching) ===
            let current_path = req_header.uri.path();
            // 查找匹配的路由
            let route = p
                .routes
                .iter()
                .filter(|r| current_path.starts_with(&r.path))
                .max_by_key(|r| r.path.len()); // 选路径最长的那个

            if let Some(r) = route {
                ctx.matched_route = Some(r.clone());

                // === 7. 路径重写 (Strip Prefix) ===
                // 必须在 request_filter 里做，修改后 session 会带着新路径去 upstream_peer
                if r.strip_prefix
                    && let Some(new_path_slice) = current_path.strip_prefix(&r.path)
                {
                    // a. 确保路径以 / 开头
                    let mut final_path = new_path_slice.to_string();
                    if final_path.is_empty() || !final_path.starts_with('/') {
                        final_path = format!("/{}", final_path);
                    }

                    // b. 补全 Query String (例如 ?id=123)
                    if let Some(query) = req_header.uri.query() {
                        final_path = format!("{}?{}", final_path, query);
                    }

                    println!("Path Rewrite: {} -> {}", current_path, final_path);

                    // c. 修改请求 URI (使用 parse 安全处理)
                    if let Ok(new_uri) = final_path.parse::<http::Uri>() {
                        // 这一步修改了发往后端的真实请求路径
                        let _ = session.req_header_mut().set_uri(new_uri);
                    } else {
                        // 极其罕见的情况：生成的路径非法
                        println!("❌ Error: Failed to parse rewritten URI");
                        session.respond_error(500).await?;
                        return Ok(true);
                    }
                }
            } else {
                // 域名对，但路径没匹配上 -> 404
                println!("No route matched for path: {}", current_path);
                session.respond_error(404).await?;
                return Ok(true);
            }
        } else {
            // 域名/端口完全没匹配上 -> 404
            println!("Project/Host not found: {}", host_with_port);
            session.respond_error(404).await?;
            return Ok(true);
        }
        // 返回 false，表示“Request Filter 通过，继续执行 upstream_peer”
        Ok(false)
    }

    async fn response_filter(
        &self,
        _session: &mut Session,
        upstream_response: &mut ResponseHeader,
        ctx: &mut Self::CTX,
    ) -> pingora::Result<()> {
        // 1. 先清理后端可能自带的 CORS 头，防止重复或冲突
        upstream_response.remove_header("Access-Control-Allow-Origin");
        upstream_response.remove_header("Access-Control-Allow-Credentials");

        // 2. 如果 request_filter 里验证通过了，这里才加头
        if let Some(allowed_origin) = &ctx.allowed_origin {
            upstream_response.insert_header("Access-Control-Allow-Origin", allowed_origin)?;
            upstream_response.insert_header("Access-Control-Allow-Credentials", "true")?;
        }

        Ok(())
    }
}
