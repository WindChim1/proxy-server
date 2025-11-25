use pingora::{proxy::http_proxy_service, server::Server};
use proxy_server::{config::RootConfig, gateway::MyGateway};
use tracing_subscriber::{EnvFilter, prelude::*};

fn main() {
    tracing_subscriber::registry()
        .with(
            // 尝试读取环境变量，读不到则默认使用 "info"
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with(tracing_subscriber::fmt::layer().with_target(true))
        .init();
    let config = RootConfig::from_file("config.json").unwrap();
    let mut my_server = Server::new(None).unwrap();
    let mut my_prox = http_proxy_service(&my_server.configuration, MyGateway::new(config.clone()));
    config.projects.iter().for_each(|p| {
        my_prox.add_tcp(p.domain.as_str());
    });
    my_server.add_service(my_prox);
    my_server.run_forever();
}
