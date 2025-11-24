use pingora::{proxy::http_proxy_service, server::Server};
use proxy_server::dyn_config::{self, MyGateway};

fn main() {
    let config = dyn_config::RootConfig::from_file("config.json").unwrap();
    let mut my_server = Server::new(None).unwrap();
    let mut my_prox = http_proxy_service(&my_server.configuration, MyGateway::new(config.clone()));
    config.projects.iter().for_each(|p| {
        my_prox.add_tcp(p.domain.as_str());
    });
    my_server.add_service(my_prox);
    my_server.run_forever();
}
