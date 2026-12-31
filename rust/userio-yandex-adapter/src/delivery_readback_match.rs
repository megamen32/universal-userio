//! Pure comparison with the identity fixed by an already submitted operation.
//! These facts are observations only, never permission or a send claim.

#[derive(Clone, Copy, Debug)]
pub struct ExpectedMessage<'a> {
    pub chat_id: &'a str,
    pub own_guid: &'a str,
    pub payload_id: &'a str,
    pub text: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DeliveryWitness<'a> {
    pub(crate) chat_id: Option<&'a str>,
    pub(crate) sender: Option<&'a str>,
    pub(crate) payload_id: Option<&'a str>,
    pub(crate) timestamp: Option<u64>,
    pub(crate) text: Option<&'a str>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ReadbackPlan {
    timestamp: u64,
    before: u64,
}

impl ReadbackPlan {
    pub(crate) fn new(status: Option<u64>, timestamp: Option<u64>) -> Option<Self> {
        if !matches!(status, Some(1 | 2)) {
            return None;
        }
        let timestamp = timestamp.filter(|&stamp| stamp > 0)?;
        Some(Self {
            timestamp,
            before: timestamp.checked_add(1)?,
        })
    }

    pub(crate) fn before(&self) -> u64 {
        self.before
    }

    pub(crate) fn timestamp(&self) -> u64 {
        self.timestamp
    }

    pub(crate) fn matches(
        &self,
        expected: &ExpectedMessage<'_>,
        row: &DeliveryWitness<'_>,
    ) -> bool {
        row.chat_id == Some(expected.chat_id)
            && row.sender == Some(expected.own_guid)
            && row.payload_id == Some(expected.payload_id)
            && row.timestamp == Some(self.timestamp)
            && row.text == Some(expected.text)
    }
}
