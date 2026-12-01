//! Optional domain-agnostic Tokio actor runtime hosting an `AppCore` state machine
//! with bounded queues, optimistic concurrency, bounded idempotency deduplication,
//! `watch` state snapshots, and `broadcast` event bus.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use fw_protocol::{
    ClientKind, CommandResponse, ERR_REVISION_CONFLICT, ERR_SHUTTING_DOWN, ERR_TIMEOUT,
    ERR_UNSUPPORTED_PROTOCOL, Envelope, PROTOCOL_VERSION, ProtocolCommand, ProtocolError,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

/// Contract implemented by each application's authoritative state machine.
pub trait AppCore: Send + Sized + 'static {
    type State: Clone + Send + Sync + 'static;
    type Command: ProtocolCommand + Send + Sync + 'static;
    type Query: Send + 'static;
    type Event: Clone + Send + Sync + 'static;
    type Custom: Send + 'static;

    fn snapshot(&self) -> Self::State;
    fn revision(&self) -> u64;
    fn dispatch(&mut self, envelope: Envelope<Self::Command>) -> CommandResponse;
    fn query(&self, query: Self::Query) -> Result<serde_json::Value, ProtocolError>;

    /// Called after every `dispatch` so the app core can emit domain events or
    /// spawn bounded background jobs via `ctx`.
    fn on_dispatch_done(
        &mut self,
        _envelope: &Envelope<Self::Command>,
        _response: &CommandResponse,
        _ctx: &RuntimeContext<Self>,
    ) {
    }

    /// Handle application-specific side-channel completions (e.g. background decode finish).
    fn handle_custom(&mut self, _msg: Self::Custom, _ctx: &RuntimeContext<Self>) {}

    /// Called once when the actor loop exits cleanly.
    fn on_shutdown(&mut self) {}
}

#[derive(Debug, Clone)]
pub struct RuntimeOptions {
    pub gateway_capacity: usize,
    pub custom_capacity: usize,
    pub event_capacity: usize,
    pub idempotency_capacity: usize,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self {
            gateway_capacity: 128,
            custom_capacity: 128,
            event_capacity: 256,
            idempotency_capacity: 256,
        }
    }
}

struct IdempotencyCache {
    capacity: usize,
    entries: VecDeque<((ClientKind, String), CommandResponse)>,
}

impl IdempotencyCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: VecDeque::with_capacity(capacity.min(64)),
        }
    }

    fn get(&self, source: ClientKind, key: &str) -> Option<CommandResponse> {
        self.entries
            .iter()
            .find(|((src, k), _)| *src == source && k == key)
            .map(|(_, resp)| {
                let mut dup = resp.clone();
                dup.deduplicated = true;
                dup
            })
    }

    fn insert(&mut self, source: ClientKind, key: String, response: CommandResponse) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(((source, key), response));
    }
}

enum GatewayMsg<A: AppCore> {
    Dispatch {
        envelope: Envelope<A::Command>,
        reply: oneshot::Sender<CommandResponse>,
    },
    Query {
        query: A::Query,
        reply: oneshot::Sender<Result<serde_json::Value, ProtocolError>>,
    },
    EmitEvent {
        event: A::Event,
    },
    Custom {
        msg: A::Custom,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

/// Sender for application-specific side-channel completions back into the actor loop.
pub struct CustomSender<M> {
    tx: mpsc::Sender<M>,
}

impl<M> Clone for CustomSender<M> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
        }
    }
}

impl<M: Send + 'static> CustomSender<M> {
    pub async fn send(&self, msg: M) -> Result<(), ProtocolError> {
        self.tx
            .send(msg)
            .await
            .map_err(|_| ProtocolError::new(ERR_SHUTTING_DOWN, "core runtime stopped"))
    }

    pub fn try_send(&self, msg: M) -> Result<(), ProtocolError> {
        self.tx
            .try_send(msg)
            .map_err(|e| ProtocolError::new(ERR_SHUTTING_DOWN, format!("custom queue error: {e}")))
    }

    pub fn blocking_send(&self, msg: M) -> Result<(), ProtocolError> {
        self.tx
            .blocking_send(msg)
            .map_err(|_| ProtocolError::new(ERR_SHUTTING_DOWN, "core runtime stopped"))
    }
}

/// Execution context passed to `AppCore` hooks inside the actor task.
pub struct RuntimeContext<A: AppCore> {
    state_tx: watch::Sender<Arc<A::State>>,
    event_tx: broadcast::Sender<A::Event>,
    seq: Arc<AtomicU64>,
    custom_tx: mpsc::Sender<A::Custom>,
}

impl<A: AppCore> RuntimeContext<A> {
    pub fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    pub fn emit_event(&self, event: A::Event) {
        let _ = self.event_tx.send(event);
    }

    pub fn publish_snapshot(&self, state: A::State) {
        let _ = self.state_tx.send(Arc::new(state));
    }

    pub fn custom_sender(&self) -> CustomSender<A::Custom> {
        CustomSender {
            tx: self.custom_tx.clone(),
        }
    }
}

/// Cloneable async handle used by GUI, Headless host, Local IPC server, and tests.
pub struct CoreHandle<A: AppCore> {
    tx: mpsc::Sender<GatewayMsg<A>>,
    state_rx: watch::Receiver<Arc<A::State>>,
    event_tx: broadcast::Sender<A::Event>,
}

impl<A: AppCore> Clone for CoreHandle<A> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            state_rx: self.state_rx.clone(),
            event_tx: self.event_tx.clone(),
        }
    }
}

impl<A: AppCore> CoreHandle<A> {
    pub async fn dispatch(
        &self,
        envelope: Envelope<A::Command>,
    ) -> Result<CommandResponse, ProtocolError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(GatewayMsg::Dispatch {
                envelope,
                reply: reply_tx,
            })
            .await
            .map_err(|_| ProtocolError::new(ERR_SHUTTING_DOWN, "core runtime stopped"))?;
        reply_rx
            .await
            .map_err(|_| ProtocolError::new(ERR_SHUTTING_DOWN, "core runtime dropped reply"))
    }

    pub async fn dispatch_timeout(
        &self,
        envelope: Envelope<A::Command>,
        timeout: Duration,
    ) -> Result<CommandResponse, ProtocolError> {
        tokio::time::timeout(timeout, self.dispatch(envelope))
            .await
            .map_err(|_| {
                ProtocolError::new(ERR_TIMEOUT, format!("dispatch timed out after {timeout:?}"))
            })?
    }

    pub async fn query(&self, query: A::Query) -> Result<serde_json::Value, ProtocolError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(GatewayMsg::Query {
                query,
                reply: reply_tx,
            })
            .await
            .map_err(|_| ProtocolError::new(ERR_SHUTTING_DOWN, "core runtime stopped"))?;
        reply_rx
            .await
            .map_err(|_| ProtocolError::new(ERR_SHUTTING_DOWN, "core runtime dropped reply"))?
    }

    pub async fn query_timeout(
        &self,
        query: A::Query,
        timeout: Duration,
    ) -> Result<serde_json::Value, ProtocolError> {
        tokio::time::timeout(timeout, self.query(query))
            .await
            .map_err(|_| {
                ProtocolError::new(ERR_TIMEOUT, format!("query timed out after {timeout:?}"))
            })?
    }

    pub async fn send_custom(&self, msg: A::Custom) -> Result<(), ProtocolError> {
        self.tx
            .send(GatewayMsg::Custom { msg })
            .await
            .map_err(|_| ProtocolError::new(ERR_SHUTTING_DOWN, "core runtime stopped"))
    }

    pub async fn emit_event(&self, event: A::Event) {
        let _ = self.tx.send(GatewayMsg::EmitEvent { event }).await;
    }

    pub async fn shutdown(&self) {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .tx
            .send(GatewayMsg::Shutdown { reply: reply_tx })
            .await
            .is_ok()
        {
            let _ = reply_rx.await;
        }
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    pub fn latest_snapshot(&self) -> Arc<A::State> {
        self.state_rx.borrow().clone()
    }

    pub fn subscribe_state(&self) -> watch::Receiver<Arc<A::State>> {
        self.state_rx.clone()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<A::Event> {
        self.event_tx.subscribe()
    }
}

pub struct CoreRuntime;

impl CoreRuntime {
    pub fn spawn<A: AppCore>(core: A) -> CoreHandle<A> {
        Self::spawn_with_options(core, RuntimeOptions::default())
    }

    pub fn spawn_with_options<A: AppCore>(core: A, options: RuntimeOptions) -> CoreHandle<A> {
        let handle = tokio::runtime::Handle::current();
        Self::spawn_on(&handle, core, options)
    }

    pub fn spawn_on<A: AppCore>(
        executor: &tokio::runtime::Handle,
        mut core: A,
        options: RuntimeOptions,
    ) -> CoreHandle<A> {
        let initial = Arc::new(core.snapshot());
        let (tx, mut rx) = mpsc::channel::<GatewayMsg<A>>(options.gateway_capacity.max(1));
        let (state_tx, state_rx) = watch::channel(initial);
        let (event_tx, _) = broadcast::channel::<A::Event>(options.event_capacity.max(1));
        let seq = Arc::new(AtomicU64::new(1));
        let (custom_tx, mut custom_rx) = mpsc::channel::<A::Custom>(options.custom_capacity.max(1));
        let mut idem_cache = IdempotencyCache::new(options.idempotency_capacity);

        let ctx = RuntimeContext {
            state_tx,
            event_tx: event_tx.clone(),
            seq,
            custom_tx,
        };

        let handle = CoreHandle {
            tx,
            state_rx,
            event_tx,
        };

        executor.spawn(async move {
            loop {
                tokio::select! {
                    maybe_msg = rx.recv() => {
                        let Some(msg) = maybe_msg else {
                            break;
                        };
                        match msg {
                            GatewayMsg::Dispatch { envelope, reply } => {
                                let resp = execute_dispatch(&mut core, &envelope, &ctx, &mut idem_cache);
                                let _ = reply.send(resp);
                            }
                            GatewayMsg::Query { query, reply } => {
                                let _ = reply.send(core.query(query));
                            }
                            GatewayMsg::EmitEvent { event } => {
                                ctx.emit_event(event);
                            }
                            GatewayMsg::Custom { msg } => {
                                let rev_before = core.revision();
                                core.handle_custom(msg, &ctx);
                                if core.revision() != rev_before {
                                    ctx.publish_snapshot(core.snapshot());
                                }
                            }
                            GatewayMsg::Shutdown { reply } => {
                                rx.close();
                                core.on_shutdown();
                                let _ = reply.send(());
                                return;
                            }
                        }
                    }
                    Some(msg) = custom_rx.recv() => {
                        let rev_before = core.revision();
                        core.handle_custom(msg, &ctx);
                        if core.revision() != rev_before {
                            ctx.publish_snapshot(core.snapshot());
                        }
                    }
                }
            }
            core.on_shutdown();
        });

        handle
    }
}

fn execute_dispatch<A: AppCore>(
    core: &mut A,
    envelope: &Envelope<A::Command>,
    ctx: &RuntimeContext<A>,
    idem_cache: &mut IdempotencyCache,
) -> CommandResponse {
    let rev_before = core.revision();

    if envelope.protocol != PROTOCOL_VERSION {
        return CommandResponse::failed(
            &envelope.id,
            rev_before,
            ProtocolError::new(
                ERR_UNSUPPORTED_PROTOCOL,
                format!(
                    "protocol version {} unsupported (expected {PROTOCOL_VERSION})",
                    envelope.protocol
                ),
            ),
        );
    }

    if let Some(key) = envelope.idempotency_key.as_deref()
        && let Some(cached) = idem_cache.get(envelope.source, key)
    {
        return cached;
    }

    if let Some(expected) = envelope.expected_revision
        && expected != rev_before
    {
        return CommandResponse::failed(
            &envelope.id,
            rev_before,
            ProtocolError::new(
                ERR_REVISION_CONFLICT,
                format!("expected revision {expected}, current revision is {rev_before}"),
            ),
        );
    }

    let resp = core.dispatch(envelope.clone());
    if core.revision() != rev_before || resp.ok {
        ctx.publish_snapshot(core.snapshot());
    }
    core.on_dispatch_done(envelope, &resp, ctx);

    if let Some(key) = envelope.idempotency_key.as_ref() {
        idem_cache.insert(envelope.source, key.clone(), resp.clone());
    }

    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct CounterState {
        revision: u64,
        value: i64,
        shutdown_called: bool,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    enum CounterCmd {
        Add(i64),
    }

    impl ProtocolCommand for CounterCmd {
        fn command_name(&self) -> &str {
            "add"
        }
    }

    #[derive(Debug, Clone)]
    enum CounterQuery {
        Value,
    }

    struct CounterCore {
        state: CounterState,
    }

    impl AppCore for CounterCore {
        type State = CounterState;
        type Command = CounterCmd;
        type Query = CounterQuery;
        type Event = u64;
        type Custom = i64;

        fn snapshot(&self) -> Self::State {
            self.state.clone()
        }

        fn revision(&self) -> u64 {
            self.state.revision
        }

        fn dispatch(&mut self, envelope: Envelope<Self::Command>) -> CommandResponse {
            match envelope.command {
                CounterCmd::Add(delta) => {
                    self.state.value += delta;
                    self.state.revision += 1;
                    CommandResponse::completed(envelope.id, self.state.revision)
                }
            }
        }

        fn query(&self, query: Self::Query) -> Result<serde_json::Value, ProtocolError> {
            match query {
                CounterQuery::Value => Ok(serde_json::json!({
                    "revision": self.state.revision,
                    "value": self.state.value,
                })),
            }
        }

        fn on_dispatch_done(
            &mut self,
            _envelope: &Envelope<Self::Command>,
            response: &CommandResponse,
            ctx: &RuntimeContext<Self>,
        ) {
            if response.ok {
                ctx.emit_event(self.state.revision);
            }
        }

        fn handle_custom(&mut self, msg: Self::Custom, _ctx: &RuntimeContext<Self>) {
            self.state.value += msg;
            self.state.revision += 1;
        }

        fn on_shutdown(&mut self) {
            self.state.shutdown_called = true;
        }
    }

    #[tokio::test]
    async fn dispatch_snapshot_revision_idempotency_and_shutdown() {
        let handle = CoreRuntime::spawn(CounterCore {
            state: CounterState {
                revision: 0,
                value: 0,
                shutdown_called: false,
            },
        });
        let mut state_rx = handle.subscribe_state();
        let mut event_rx = handle.subscribe_events();

        // 1. Mutation publishes snapshot and event
        let env1 =
            Envelope::new("r1", ClientKind::Cli, CounterCmd::Add(5)).with_idempotency_key("k1");
        let resp1 = handle.dispatch(env1).await.unwrap();
        assert!(resp1.ok);
        assert!(!resp1.deduplicated);
        assert_eq!(resp1.revision, 1);
        state_rx.changed().await.unwrap();
        assert_eq!(state_rx.borrow().value, 5);
        assert_eq!(event_rx.recv().await.unwrap(), 1);

        // 2. Duplicate idempotency key does NOT re-apply mutation
        let env_dup = Envelope::new("r1-retry", ClientKind::Cli, CounterCmd::Add(5))
            .with_idempotency_key("k1");
        let resp_dup = handle.dispatch(env_dup).await.unwrap();
        assert!(resp_dup.ok);
        assert!(resp_dup.deduplicated);
        assert_eq!(resp_dup.revision, 1);
        assert_eq!(handle.latest_snapshot().value, 5);

        // 3. Revision conflict rejected cleanly
        let env_conflict =
            Envelope::new("r2", ClientKind::Cli, CounterCmd::Add(1)).with_expected_revision(0);
        let resp_conflict = handle.dispatch(env_conflict).await.unwrap();
        assert!(!resp_conflict.ok);
        assert_eq!(resp_conflict.error.unwrap().code, ERR_REVISION_CONFLICT);

        // 4. Query does not mutate state
        let q = handle.query(CounterQuery::Value).await.unwrap();
        assert_eq!(q["value"], 5);
        assert_eq!(q["revision"], 1);

        // 5. Shutdown closes gateway and returns structured error afterwards
        handle.shutdown().await;
        assert!(handle.is_closed());
        let after = handle
            .dispatch(Envelope::new("r3", ClientKind::Cli, CounterCmd::Add(1)))
            .await;
        assert_eq!(after.unwrap_err().code, ERR_SHUTTING_DOWN);
    }
}
