//! Serial recognition's per-call carry and evidence ordering.
//! The existing host owns the provider, speech policy and evidence effects.
#[derive(Default)]
pub struct RecognitionState {
    carry: Vec<u8>,
    ended: Option<f64>,
    oldest: Option<f64>,
    seconds: f64,
    utterance: u64,
    evidence: u64,
}

impl RecognitionState {
    fn valid_time(at: Option<f64>) -> Result<(), &'static str> {
        if at.is_some_and(|value| !value.is_finite()) {
            return Err("invalid recognition timestamp");
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.carry=Vec::new();
        self.ended=None;
        self.oldest=None;
        self.seconds=0.;
    }

    pub fn separate(&mut self, at:Option<f64>, size:usize)->Result<Option<Vec<u8>>,&'static str> {
        Self::valid_time(at)?;
        if let (Some(at),Some(ended))=(at,self.ended) {
            if !self.carry.is_empty() && at-ended-size as f64/16000. > 1.5 {
                let previous=std::mem::take(&mut self.carry);
                self.clear();
                return Ok(Some(previous));
            }
        }
        Ok(None)
    }

    pub fn append(&mut self, pcm:&[u8], at:Option<f64>)->Result<&[u8],&'static str> {
        Self::valid_time(at)?;
        self.carry.try_reserve(pcm.len()).map_err(|_|"recognition carry allocation failed")?;
        self.carry.extend_from_slice(pcm);
        if let Some(at)=at {
            self.ended=Some(self.ended.map_or(at,|ended|ended.max(at)));
            self.oldest=Some(self.oldest.map_or(at,|oldest|oldest.min(at)));
        }
        Ok(&self.carry)
    }

    pub fn snapshot(&self)->&[u8] { &self.carry }

    pub fn elapsed(&mut self,seconds:f64)->Result<(),&'static str> {
        let total=self.seconds+seconds;
        if seconds<0. || !total.is_finite() {
            return Err("invalid recognition elapsed time");
        }
        self.seconds=total;
        Ok(())
    }

    pub fn saturated(&self)->bool { self.carry.len()>640000 }

    pub fn next_utterance(&mut self)->Result<u64,&'static str> {
        self.utterance=self.utterance.checked_add(1).ok_or("recognition sequence exhausted")?;
        Ok(self.utterance)
    }

    pub fn take_recognized(&mut self)->(Option<f64>,f64,Option<f64>) {
        let record=(self.ended,self.seconds,self.oldest);
        self.clear();
        record
    }

    pub fn next_evidence(&mut self)->Result<u64,&'static str> {
        let number=self.evidence;
        self.evidence=self.evidence.checked_add(1).ok_or("evidence sequence exhausted")?;
        Ok(number)
    }
}

#[cfg(test)]
#[path = "voice_recognition_state_tests.rs"]
mod tests;
