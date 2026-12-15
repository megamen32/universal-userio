use std::io::Read;
use std::path::Path;
use userio_telegram_grammers::native::OwnershipGuard;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let dir = Path::new(&args[1]);
    let guard = match args[2].as_str() {
        "rust" | "account" => OwnershipGuard::live(dir, &args[3], &vec![u8::from_str_radix(&args[4], 16)?; 256])?,
        _ => return Err("bad fixture".into()),
    };
    if args.get(5).is_some_and(|arg| arg == "fail-before-ready") {
        drop(guard);
        return Err("synthetic startup failure".into());
    }
    println!("held");
    let mut buf = Vec::new();
    std::io::stdin().read_to_end(&mut buf)?;
    drop(guard);
    Ok(())
}
