
fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args_os();
    let _program = args.next();
    if args.next().as_deref() == Some(std::ffi::OsStr::new("convert-session")) {
        return userio_telegram_grammers::convert::run(args);
    }
    userio_telegram_grammers::server::run()
}
