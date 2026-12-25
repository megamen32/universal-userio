pub mod files;
pub mod mount;
pub mod receive;
pub mod wire;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Invalid,
    Scope,
    Collision,
    Unavailable,
}
pub type Result<T> = std::result::Result<T, Failure>;
impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Scope => "scope",
            Self::Collision => "collision",
            Self::Unavailable => "unavailable",
        }
    }
}
