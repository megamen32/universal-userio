use grammers_tl_types::{enums, functions};
use opentele2_grammers::client::Invoker;

pub async fn remote<I: Invoker>(invoker: &I, expected: i64) -> Result<(), &'static str> {
    if expected <= 0 { return Err("invalid identity"); }
    invoker.invoke(&functions::updates::GetState {}).await.map_err(|_| "authorization unavailable")?;
    let users = invoker.invoke(&functions::users::GetUsers { id: vec![enums::InputUser::UserSelf] }).await.map_err(|_| "identity unavailable")?;
    match users.as_slice() {
        [enums::User::User(user)] if user.id == expected && user.is_self && !user.deleted && !user.min => Ok(()),
        _ => Err("identity mismatch"),
    }
}
