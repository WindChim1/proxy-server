use async_trait::async_trait;
use pingora::{
    Error,
    ErrorType::HTTPStatus,
    http::ResponseHeader,
    prelude::HttpPeer,
    proxy::{ProxyHttp, Session},
};
use serde::{Deserialize, Serialize};
use std::{fs::File, sync::Arc};
use tokio::sync::RwLock;

use crate::host_check::has_port;

// {
//   "projects": [
//     {
//       "id": "p1",
//       "name": "电商系统",
//       "domain": "shop.example.com",
//       "frontend_origins": [
//         "https://www.example.com"
//       ],
//       "routes": [
//         {
//           "path": "/api/orders",
//           "upstream": "locahost:8081",
//           "strip_prefix": true
//           // 效果：访问 shop.example.com/api/orders/1 -> 转发到 10.0.0.1:8081/1
//         },
//         {
//           "path": "/static",
//           "upstream": "locahost:8082",
//           "strip_prefix": false
//           // 效果：访问 shop.example.com/static/img.png -> 转发到 10.0.0.2:80/static/img.png
//         }
//       ]
//     }
//   ]
// }
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RootConfig {
    pub projects: Vec<ProjectConfig>,
}
impl RootConfig {
    pub fn from_file(path: &str) -> Result<Self, serde_json::Error> {
        let file = File::open(path).unwrap();
        serde_json::from_reader(file)
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ProjectConfig {
    pub id: String,
    pub name: String,
    pub domain: String, // 比如 "admin.example.com或者172.16.100.201:8848"
    pub frontend_origins: Vec<String>, // 允许跨域的前端地址
    pub routes: Vec<RouteConfig>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RouteConfig {
    pub path: String,
    pub upstream: String,
    pub strip_prefix: bool,
}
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
            let addr = match has_port(addr) {
                Some(_) => addr.to_string(),
                None => {
                    format!("{}:80", addr)
                }
            };
            let peer = Box::new(HttpPeer::new(addr, false, "".to_string()));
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
            let route = p.routes.iter().find(|r| current_path.starts_with(&r.path));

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

    // async fn request_filter(
    //     &self,
    //     session: &mut Session,
    //     ctx: &mut Self::CTX,
    // ) -> pingora::Result<bool> {
    //     let config = self.config.read().await;
    //     let req_header = session.req_header();
    //
    //     // 1. 获取 Host (优先读 Header，因为浏览器一定会带 Host 头)
    //     // 这里的 host_with_port 可能是 "127.0.0.1:6188" 或 "admin.example.com"
    //     let host_with_port = req_header
    //         .headers
    //         .get("Host")
    //         .and_then(|h| h.to_str().ok())
    //         .unwrap_or("");
    //
    //     println!(
    //         "Request -> Host: [{}], Path: [{}]",
    //         host_with_port,
    //         req_header.uri.path()
    //     );
    //
    //     // 2. 匹配 Project
    //     let project = config.projects.iter().find(|p| p.domain == host_with_port);
    //
    //     if let Some(p) = project {
    //         ctx.matched_project = Some(p.clone());
    //
    //         // === 3. CORS 逻辑处理 (严格模式) ===
    //
    //         // 获取请求里的 Origin 头 (如果没有 Origin，通常不是跨域请求，比如 curl 或后端调用)
    //         let request_origin = req_header
    //             .headers
    //             .get("Origin")
    //             .and_then(|h| h.to_str().ok());
    //
    //         let mut is_origin_allowed = false;
    //
    //         // 只有当请求带有 Origin 头时，才去校验白名单
    //         if let Some(origin_str) = request_origin {
    //             println!("CORS Check -> Request Origin: [{}]", origin_str);
    //
    //             // 检查白名单
    //             if p.frontend_origins
    //                 .iter()
    //                 .any(|allowed| allowed == origin_str)
    //             {
    //                 is_origin_allowed = true;
    //                 // 记录到上下文，供 response_filter 使用
    //                 ctx.allowed_origin = Some(origin_str.to_string());
    //                 println!("CORS Check -> Allowed ✅");
    //             } else {
    //                 println!("CORS Check -> Denied ❌ (Not in whitelist)");
    //             }
    //         }
    //
    //         // 处理 OPTIONS 预检请求
    //         if req_header.method == http::Method::OPTIONS {
    //             if is_origin_allowed {
    //                 // A. 允许的情况：返回 204 + CORS 头
    //                 let origin_str = request_origin.unwrap(); // 这里肯定有值
    //                 let mut resp = ResponseHeader::build(204, None)?;
    //
    //                 resp.insert_header("Access-Control-Allow-Origin", origin_str)?;
    //                 resp.insert_header(
    //                     "Access-Control-Allow-Methods",
    //                     "GET, POST, PUT, DELETE, PATCH, OPTIONS",
    //                 )?;
    //                 resp.insert_header(
    //                     "Access-Control-Allow-Headers",
    //                     "Content-Type, Authorization, X-Requested-With, X-My-Custom-Header",
    //                 )?;
    //                 resp.insert_header("Access-Control-Allow-Credentials", "true")?;
    //                 resp.insert_header("Access-Control-Max-Age", "3600")?; // 缓存1小时
    //
    //                 session.write_response_header(Box::new(resp), true).await?;
    //                 return Ok(true); // 拦截成功，结束
    //             } else {
    //                 // B. 不允许的情况：直接返回 403 Forbidden
    //                 // 这样浏览器就知道预检失败了，不会再发后续请求
    //                 println!("Blocking unauthorized OPTIONS request");
    //                 session.respond_error(403).await?;
    //                 return Ok(true); // 拦截成功，结束
    //             }
    //         }
    //
    //         // === 4. 路由匹配 (Route Matching) ===
    //         let current_path = req_header.uri.path();
    //         // 找到最长匹配的路由 (防止 /api 和 /api/v2 冲突，虽然这里简单用 find 也可以)
    //         let route = p.routes.iter().find(|r| current_path.starts_with(&r.path));
    //
    //         if let Some(r) = route {
    //             ctx.matched_route = Some(r.clone());
    //
    //             // === 5. 路径重写 (Strip Prefix) ===
    //             // 场景：网关 /api/users -> 后端 /users
    //             if r.strip_prefix {
    //                 // 从当前路径中切掉前缀
    //                 if let Some(new_path_slice) = current_path.strip_prefix(&r.path) {
    //                     // 如果切完是空的 (比如 /api)，补一个 /
    //                     let mut final_path = new_path_slice.to_string();
    //                     if final_path.is_empty() || !final_path.starts_with('/') {
    //                         final_path = format!("/{}", final_path);
    //                     }
    //
    //                     // 别忘了把 Query String (?id=1) 带上
    //                     if let Some(query) = req_header.uri.query() {
    //                         final_path = format!("{}?{}", final_path, query);
    //                     }
    //
    //                     println!("Rewriting Path: {} -> {}", current_path, final_path);
    //
    //                     // 修改请求对象的 URI，这样发给后端的就是去掉了前缀的路径
    //                     // parse::<http::Uri>() 可能会失败，生产环境建议处理一下 error
    //                     if let Ok(new_uri) = final_path.parse::<http::Uri>() {
    //                         session.req_header_mut().set_uri(new_uri);
    //                     }
    //                 }
    //             }
    //         } else {
    //             // 域名对，但路径没匹配上 -> 404
    //             println!("Route not matched for path: {}", current_path);
    //             session.respond_error(404).await?;
    //             return Ok(true);
    //         }
    //     } else {
    //         // 域名没匹配上 -> 404
    //         println!("Project domain not found: {}", host_with_port);
    //         session.respond_error(404).await?;
    //         return Ok(true);
    //     }
    //
    //     // 返回 false，表示没有拦截，请继续去连接 upstream
    //     Ok(false)
    // }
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
