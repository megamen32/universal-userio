mod server;
mod store;
mod drafts;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    server::run()
}
