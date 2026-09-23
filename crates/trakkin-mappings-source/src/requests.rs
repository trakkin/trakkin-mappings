use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub(crate) struct RequestCounts {
    pub total: u64,
    pub endpoints: BTreeMap<String, u64>,
}

#[derive(Clone, Default)]
pub struct RequestCounter(Arc<Mutex<RequestCounts>>);

impl RequestCounter {
    pub fn used(&self) -> u64 {
        self.0.lock().expect("request counter lock").total
    }

    pub fn endpoints(&self) -> BTreeMap<String, u64> {
        self.snapshot().endpoints
    }

    pub(crate) fn snapshot(&self) -> RequestCounts {
        self.0.lock().expect("request counter lock").clone()
    }

    pub(crate) fn record(&self, endpoint: &str) {
        let mut counts = self.0.lock().expect("request counter lock");
        counts.total += 1;
        if let Some(count) = counts.endpoints.get_mut(endpoint) {
            *count += 1;
        } else {
            *counts.endpoints.entry(endpoint.into()).or_default() += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_clients_share_request_counts() {
        let requests = RequestCounter::default();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let requests = requests.clone();
                scope.spawn(move || {
                    for _ in 0..1000 {
                        requests.record("GET /tv/{id}");
                    }
                });
            }
        });
        assert_eq!(requests.used(), 4000);
        assert_eq!(requests.endpoints()["GET /tv/{id}"], 4000);
    }
}
