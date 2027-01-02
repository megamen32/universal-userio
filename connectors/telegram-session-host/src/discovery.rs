use std::collections::HashSet;

use super::*;
use std::collections::HashMap;
use std::thread::JoinHandle;

pub(super) type Routes = Arc<Mutex<HashMap<String, Arc<AccountApp>>>>;

pub(super) fn watch(runtime: Arc<lifecycle::Runtime>, routes: Routes, legacy: Option<String>) {
    let mut discovery = Discovery::default();
    let mut readers: HashMap<String, (Arc<AtomicBool>, JoinHandle<()>)> = HashMap::new();
    let mut last_snapshot = std::time::Instant::now();
    loop {
        let snapshot = match accounts::read(&runtime.client, &runtime.broker) {
            Ok(mut ids) => {
                last_snapshot = std::time::Instant::now();
                ids.retain(|id| Some(id) != legacy.as_ref());
                Some(ids)
            }
            Err(_) if last_snapshot.elapsed() >= Duration::from_secs(300) => Some(Vec::new()),
            Err(_) => None,
        };
        let (_, removed) = discovery.reconcile(snapshot.as_deref());
        for id in removed {
            if let Some((wanted, _)) = readers.get(&id) {
                wanted.store(false, SeqCst);
            }
        }
        readers.retain(|_, (_, worker)| !worker.is_finished());
        for id in &discovery.active {
            if readers.contains_key(id) {
                continue;
            }
            let wanted = Arc::new(AtomicBool::new(true));
            let (runtime, routes, account, keep) =
                (runtime.clone(), routes.clone(), id.clone(), wanted.clone());
            if let Ok(worker) =
                thread::Builder::new().spawn(move || runtime.run(&account, &keep, &routes))
            {
                readers.insert(id.clone(), (wanted, worker));
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

#[derive(Default)]
pub(super) struct Discovery {
    active: HashSet<String>,
}

impl Discovery {
    pub(super) fn reconcile(&mut self, accounts: Option<&[String]>) -> (Vec<String>, Vec<String>) {
        let Some(accounts) = accounts else {
            return (Vec::new(), Vec::new());
        };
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
        assert_eq!(
            discovery.reconcile(Some(&["one".into()])),
            (vec!["one".into()], Vec::<String>::new())
        );
        assert_eq!(
            discovery.reconcile(Some(&["one".into(), "two".into()])),
            (vec!["two".into()], Vec::<String>::new())
        );
    }

    #[test]
    fn removed_account_stops() {
        let mut discovery = Discovery::default();
        discovery.reconcile(Some(&["one".into(), "two".into()]));
        assert_eq!(
            discovery.reconcile(Some(&["one".into()])),
            (Vec::<String>::new(), vec!["two".into()])
        );
    }

    #[test]
    fn without_consumer_nothing_is_read() {
        let mut discovery = Discovery::default();
        assert_eq!(
            discovery.reconcile(None),
            (Vec::<String>::new(), Vec::<String>::new())
        );
    }
}
