use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Discovery {
    active: HashSet<String>,
}

impl Discovery {
    pub(super) fn reconcile(&mut self, accounts: Option<&[String]>) -> (Vec<String>, Vec<String>) {
        let Some(accounts) = accounts else { return (Vec::new(), Vec::new()) };
        let next: HashSet<_> = accounts.iter().cloned().collect();
        let started = next.difference(&self.active).cloned().collect();
        let stopped = self.active.difference(&next).cloned().collect();
        self.active = next;
        (started, stopped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_account_appears_while_running_without_restart() {
        let mut discovery = Discovery::default();
        assert_eq!(discovery.reconcile(Some(&["one".into()])), (vec!["one".into()], Vec::<String>::new()));
        assert_eq!(discovery.reconcile(Some(&["one".into(), "two".into()])), (vec!["two".into()], Vec::<String>::new()));
    }

    #[test]
    fn removed_account_stops() {
        let mut discovery = Discovery::default();
        discovery.reconcile(Some(&["one".into(), "two".into()]));
        assert_eq!(discovery.reconcile(Some(&["one".into()])), (Vec::<String>::new(), vec!["two".into()]));
    }

    #[test]
    fn without_consumer_nothing_is_read() {
        let mut discovery = Discovery::default();
        assert_eq!(discovery.reconcile(None), (Vec::<String>::new(), Vec::<String>::new()));
    }
}
