mod server;
mod store;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    server::run()
}
