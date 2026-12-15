use grammers_mtsender::InvocationError;
use grammers_tl_types::enums;
use opentele2_grammers::client::Invoker;

pub struct Verified<'a,I> { invoker:I, _guard:&'a crate::native::OwnershipGuard }

impl<'a,I: Invoker> Verified<'a,I> {
    pub async fn start(invoker:I, expected:i64, guard:&'a crate::native::OwnershipGuard) -> Result<Self, &'static str> {
        if !guard.matches(expected) { return Err("ownership identity mismatch"); }
        crate::verify::remote(&invoker,expected).await?;
        Ok(Self { invoker, _guard:guard })
    }
    pub async fn history(&self, peer:enums::InputPeer, limit:i32) -> Result<enums::messages::Messages,InvocationError> {
        crate::operations::history(&self.invoker,peer,limit).await
    }
}
