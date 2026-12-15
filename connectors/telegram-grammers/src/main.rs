
fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    userio_telegram_grammers::server::run()
}
