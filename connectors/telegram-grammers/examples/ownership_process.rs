use std::io::Read;
use std::path::Path;
use userio_telegram_grammers::native::OwnershipGuard;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let dir = Path::new(&args[1]);
    let guard = match args[2].as_str() {
        "unknown" => OwnershipGuard::unknown(dir)?,
        "rust" => OwnershipGuard::rust_admission(dir)?,
        "account" => OwnershipGuard::account(dir, &args[3], &vec![u8::from_str_radix(&args[4], 16)?; 256])?,
        _ => return Err("bad fixture".into()),
    };
    println!("held");
    let mut buf = Vec::new();
    std::io::stdin().read_to_end(&mut buf)?;
    drop(guard);
    Ok(())
}
