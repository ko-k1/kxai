//! Connection-owned event subscriptions.

use std::collections::HashMap;

use koteli_application::daemon::{
    DaemonApplicationError, EventService, EventServiceError, EventStream, EventStreamFilter,
};
use koteli_protocol::{
    EventFrame, EventGap, EventGapFrame, RequestEnvelope, ResponseEnvelope, SubscribeParams,
    SubscribeResult, SubscriptionFrame, UnsubscribeParams, UnsubscribeResult,
};
use tokio::task::JoinHandle;
use tracing::{error, warn};

use super::SharedWriter;
use super::response::{
    params_error_response, parse_params, send_message, serialized_response, service_error_response,
};

pub(super) struct SubscriptionSet {
    next_id: u64,
    tasks: HashMap<u64, JoinHandle<()>>,
}

impl Drop for SubscriptionSet {
    fn drop(&mut self) {
        for task in self.tasks.values() {
            task.abort();
        }
    }
}

pub(super) struct PreparedSubscription {
    id: u64,
    source: SubscriptionSource,
}

enum SubscriptionSource {
    Events(EventStream),
    Gap(EventGap),
}

impl SubscriptionSet {
    pub(super) fn new() -> Self {
        Self {
            next_id: 1,
            tasks: HashMap::new(),
        }
    }

    pub(super) async fn prepare(
        &mut self,
        request: &RequestEnvelope,
        service: &EventService,
    ) -> Result<(ResponseEnvelope, PreparedSubscription), Box<ResponseEnvelope>> {
        let params: SubscribeParams = parse_params(request)
            .map_err(|error| Box::new(params_error_response(request, error)))?;
        let filter = EventStreamFilter::try_from(params.filter)
            .map_err(|error| Box::new(service_error_response(request.id, error)))?;
        let id = self.allocate_id();
        let (start_cursor, source) = match service.subscribe(filter, params.cursor).await {
            Ok(stream) => (stream.start_cursor(), SubscriptionSource::Events(stream)),
            Err(EventServiceError::Gap(gap)) => {
                (gap.requested_cursor, SubscriptionSource::Gap(gap))
            }
            Err(EventServiceError::Internal(message)) => {
                return Err(Box::new(service_error_response(
                    request.id,
                    DaemonApplicationError::Internal(format!(
                        "failed to open event subscription: {message}"
                    )),
                )));
            }
        };
        let response = serialized_response(
            request.id,
            SubscribeResult {
                subscription_id: id,
                start_cursor,
            },
        );
        Ok((response, PreparedSubscription { id, source }))
    }

    pub(super) fn activate(&mut self, prepared: PreparedSubscription, writer: SharedWriter) {
        let id = prepared.id;
        let task = tokio::spawn(forward_subscription(prepared, writer));
        let previous = self.tasks.insert(id, task);
        debug_assert!(previous.is_none());
    }

    pub(super) async fn unsubscribe(&mut self, request: &RequestEnvelope) -> ResponseEnvelope {
        let params: UnsubscribeParams = match parse_params(request) {
            Ok(params) => params,
            Err(error) => return params_error_response(request, error),
        };
        let id = match params {
            UnsubscribeParams::Id { subscription_id } => subscription_id,
            UnsubscribeParams::Value(subscription_id) => subscription_id,
        };
        if let Some(task) = self.tasks.remove(&id) {
            task.abort();
            join_subscription(id, task).await;
        }
        serialized_response(request.id, UnsubscribeResult { unsubscribed: id })
    }

    pub(super) async fn reap_finished(&mut self) {
        let finished: Vec<_> = self
            .tasks
            .iter()
            .filter_map(|(id, task)| task.is_finished().then_some(*id))
            .collect();
        for id in finished {
            if let Some(task) = self.tasks.remove(&id) {
                join_subscription(id, task).await;
            }
        }
    }

    pub(super) async fn shutdown(&mut self) {
        let tasks = std::mem::take(&mut self.tasks);
        for task in tasks.values() {
            task.abort();
        }
        for (id, task) in tasks {
            join_subscription(id, task).await;
        }
    }

    fn allocate_id(&mut self) -> u64 {
        loop {
            let id = self.next_id;
            self.next_id = self.next_id.checked_add(1).unwrap_or(1);
            if id != 0 && !self.tasks.contains_key(&id) {
                return id;
            }
        }
    }
}

async fn forward_subscription(mut prepared: PreparedSubscription, writer: SharedWriter) {
    match &mut prepared.source {
        SubscriptionSource::Gap(gap) => {
            let frame = SubscriptionFrame::Gap(EventGapFrame {
                subscription_id: prepared.id,
                gap: gap.clone(),
            });
            let _ = send_message(&writer, &frame).await;
        }
        SubscriptionSource::Events(stream) => loop {
            let frame = match stream.recv().await {
                Ok(Some(event)) => SubscriptionFrame::Event(Box::new(EventFrame {
                    subscription_id: prepared.id,
                    cursor: event.cursor,
                    event: event.record,
                })),
                Ok(None) => break,
                Err(EventServiceError::Gap(gap)) => {
                    let frame = SubscriptionFrame::Gap(EventGapFrame {
                        subscription_id: prepared.id,
                        gap,
                    });
                    let _ = send_message(&writer, &frame).await;
                    break;
                }
                Err(EventServiceError::Internal(message)) => {
                    error!(
                        subscription_id = prepared.id,
                        %message,
                        "event subscription failed"
                    );
                    break;
                }
            };
            if let Err(error) = send_message(&writer, &frame).await {
                warn!(
                    subscription_id = prepared.id,
                    %error,
                    "event subscription write failed"
                );
                break;
            }
        },
    }
}

async fn join_subscription(id: u64, task: JoinHandle<()>) {
    if let Err(error) = task.await
        && !error.is_cancelled()
    {
        error!(subscription_id = id, %error, "subscription task failed");
    }
}
