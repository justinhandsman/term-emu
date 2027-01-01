//! Native bidirectional Agent IRC bus eliminating `agent://` file writes and `<irc>` XML scraping.

use crate::events::AgentEvent;
use crate::store::now_ms;
use emu_protocol::emu_ext::IrcPacketNotification;
use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use tokio::sync::broadcast;
use uuid::Uuid;

pub struct IrcBus {
    session_id: String,
    inboxes: Mutex<HashMap<String, VecDeque<IrcPacketNotification>>>,
    history: Mutex<Vec<IrcPacketNotification>>,
    event_tx: broadcast::Sender<AgentEvent>,
}

impl IrcBus {
    pub fn new(session_id: String, event_tx: broadcast::Sender<AgentEvent>) -> Self {
        Self {
            session_id,
            inboxes: Mutex::new(HashMap::new()),
            history: Mutex::new(Vec::new()),
            event_tx,
        }
    }

    pub fn send(
        &self,
        from: impl Into<String>,
        to: impl Into<String>,
        body: impl Into<String>,
        channel: Option<String>,
    ) -> IrcPacketNotification {
        let pkt = IrcPacketNotification {
            session_id: self.session_id.clone(),
            message_id: Uuid::new_v4().to_string(),
            from: from.into(),
            to: to.into(),
            body: body.into(),
            timestamp_ms: now_ms(),
            channel,
        };
        {
            let mut inboxes = self.inboxes.lock();
            inboxes
                .entry(pkt.to.clone())
                .or_default()
                .push_back(pkt.clone());
        }
        self.history.lock().push(pkt.clone());
        let _ = self.event_tx.send(AgentEvent::IrcMessage(pkt.clone()));
        pkt
    }

    pub fn drain_inbox(&self, agent_id: &str) -> Vec<IrcPacketNotification> {
        let mut inboxes = self.inboxes.lock();
        inboxes
            .get_mut(agent_id)
            .map(|q| q.drain(..).collect())
            .unwrap_or_default()
    }

    pub fn history(&self) -> Vec<IrcPacketNotification> {
        self.history.lock().clone()
    }
}
