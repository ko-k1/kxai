use kxai_shared::id::TaskId;
use kxai_shared::protocol::SubmitTaskParams;

use super::DaemonHandle;

impl DaemonHandle {
    pub fn cancel_task(&self, id: &TaskId) {
        if let Some(ref client) = self.client.clone() {
            let client = client.clone();
            let id = *id;
            tokio::spawn(async move {
                let mut c = client.lock().await;
                let _ = c.cancel_task(&id).await;
            });
        }
    }

    pub fn retry_task(&self, id: &TaskId) {
        if let Some(ref client) = self.client.clone() {
            let client = client.clone();
            let id = *id;
            tokio::spawn(async move {
                let mut c = client.lock().await;
                let _ = c.retry_task(&id).await;
            });
        }
    }

    pub fn submit_task(&self, description: &str, targets: &str) {
        if let Some(ref client) = self.client.clone() {
            let desc = description.to_string();
            let targets_str = targets.to_string();
            let client = client.clone();
            tokio::spawn(async move {
                let targets_list: Vec<&str> = targets_str
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect();
                let mut c = client.lock().await;
                let _ = c
                    .submit_task(SubmitTaskParams::new(
                        &desc,
                        targets_list.iter().copied(),
                        "auto",
                    ))
                    .await;
            });
        }
    }
}
