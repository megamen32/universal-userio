// Explicitly effectful boundary example; no code in this fixture is executed.
pub fn observed_time() -> std::time::SystemTime {
    std::time::SystemTime::now()
}
