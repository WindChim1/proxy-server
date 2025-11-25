///判断是否为安全协议
pub fn is_safe(addr_str: &str) -> bool {
    addr_str.starts_with("https://") || addr_str.starts_with("HTTPS://")
}

/// 第一步：剥离地址中的协议前缀（http://、https://，忽略大小写）
pub fn strip_protocol(addr_str: &str) -> &str {
    // 匹配 http:// 或 https://（大小写不敏感，如 HTTP://、Https://）
    if let Some(stripped) = addr_str
        .strip_prefix("http://")
        .or(addr_str.strip_prefix("HTTP://"))
        .or(addr_str.strip_prefix("https://"))
        .or(addr_str.strip_prefix("HTTPS://"))
    {
        stripped
    } else {
        addr_str // 无协议前缀，直接返回原字符串
    }
}

/// 第二步：判断地址是否携带端口（支持协议前缀、IPv4、IPv6、域名）
/// 返回：Some(端口字符串) → 携带端口；None → 未携带端口
pub fn has_port(addr_str: &str) -> Option<&str> {
    // 先剥离协议前缀（关键步骤）
    let addr = strip_protocol(addr_str);

    // 后续逻辑和之前一致，但基于剥离协议后的地址判断
    // 情况1：IPv6 格式（[IP]:端口）
    if addr.starts_with('[') {
        let (after_bracket, port) = addr.split_once("]:")?;
        if !after_bracket.contains('[') && !port.is_empty() {
            return Some(port);
        }
    }
    // 情况2：IPv4/域名格式（最后一个 : 后非空）
    else {
        let (_, port) = addr.rsplit_once(':')?;
        if !port.is_empty() {
            return Some(port);
        }
    }

    None
}

/// 扩展：解析完整地址（剥离协议 + 判断端口类型 + 校验端口有效性）
/// 适合实际业务场景（如 Pingora 配置、HTTP 客户端）
pub fn parse_full_addr(addr_str: &str) -> Result<(String, Option<u32>), String> {
    let addr = strip_protocol(addr_str);

    // 解析端口
    let (host, port) = if addr.starts_with('[') {
        // IPv6 格式
        let (after_bracket, port_str) = addr
            .split_once("]:")
            .ok_or(format!("无效的 IPv6 格式：{}", addr_str))?;
        let host = format!("[{}]", after_bracket); // 保留 [ ] 格式
        let port = if !port_str.is_empty() {
            Some(
                port_str
                    .parse::<u32>()
                    .map_err(|_| format!("无效端口：{}", port_str))?,
            )
        } else {
            None
        };
        (host, port)
    } else {
        // IPv4/域名格式
        if let Some((host, port_str)) = addr.rsplit_once(':') {
            if !port_str.is_empty() {
                // 有端口，校验有效性
                let port = port_str
                    .parse::<u32>()
                    .map_err(|_| format!("无效端口：{}", port_str))?;
                if !(1..=65535).contains(&port) {
                    return Err(format!("端口超出范围（1~65535）：{}", port));
                }
                (host.to_string(), Some(port))
            } else {
                // 末尾有 : 但无端口 → 视为无端口
                (addr.to_string(), None)
            }
        } else {
            // 无 : → 无端口
            (addr.to_string(), None)
        }
    };

    // 校验端口有效性（如果有）
    if let Some(port) = port
        && !(1..=65535).contains(&port)
    {
        return Err(format!("端口超出范围（1~65535）：{}", port));
    }

    Ok((host, port))
}

// 测试用例（覆盖协议前缀场景）
#[cfg(test)]
mod tests {
    use super::*;

    // 带协议前缀 + 携带端口 → 正确识别
    #[test]
    fn test_protocol_with_port() {
        assert_eq!(has_port("https://example.com:443"), Some("443"));
        assert_eq!(has_port("http://192.168.1.1:8080"), Some("8080"));
        assert_eq!(has_port("HTTPS://[::1]:80"), Some("80"));
        assert_eq!(has_port("Http://localhost:3000"), Some("3000"));
    }

    // 带协议前缀 + 无端口 → 正确识别
    #[test]
    fn test_protocol_no_port() {
        assert_eq!(has_port("https://example.com"), None);
        assert_eq!(has_port("http://192.168.1.1"), None);
        assert_eq!(has_port("HTTPS://[::1]"), None);
    }

    // 无协议前缀 → 兼容之前的场景
    #[test]
    fn test_no_protocol() {
        assert_eq!(has_port("example.com:443"), Some("443"));
        assert_eq!(has_port("192.168.1.1"), None);
    }

    // 解析完整地址测试
    #[test]
    fn test_parse_full_addr() {
        let (host, port) = parse_full_addr("https://example.com:443").unwrap();
        assert_eq!(host, "example.com");
        assert_eq!(port, Some(443));

        let (host, port) = parse_full_addr("http://[::1]:8080").unwrap();
        assert_eq!(host, "[::1]");
        assert_eq!(port, Some(8080));

        let (host, port) = parse_full_addr("HTTPS://localhost").unwrap();
        assert_eq!(host, "localhost");
        assert_eq!(port, None);

        let result = parse_full_addr("http://example.com:70000");
        assert!(result.is_err()); // 端口超出范围
    }
}
