use koteli_shared::id::AgentId;
use koteli_shared::message::Message;
use tokio::sync::mpsc;

const MAILBOX_CAPACITY: usize = 64;

pub struct Mailbox {
    pub agent_id: AgentId,
    tx: mpsc::Sender<Message>,
    rx: Option<mpsc::Receiver<Message>>,
}

impl Mailbox {
    pub fn new(agent_id: AgentId) -> Self {
        let (tx, rx) = mpsc::channel(MAILBOX_CAPACITY);
        Self {
            agent_id,
            tx,
            rx: Some(rx),
        }
    }

    pub fn sender(&self) -> mpsc::Sender<Message> {
        self.tx.clone()
    }

    pub fn receiver(&mut self) -> Option<mpsc::Receiver<Message>> {
        self.rx.take()
    }

    pub async fn send(&self, msg: Message) -> Result<(), mpsc::error::SendError<Message>> {
        self.tx.send(msg).await
    }
}
