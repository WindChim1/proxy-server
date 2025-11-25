use std::fs::File;

use serde::{Deserialize, Serialize};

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
