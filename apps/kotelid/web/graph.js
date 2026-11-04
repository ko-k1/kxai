// Agent node graph for the dashboard: folds agent and task events into
// nodes, lays them out left to right, and does the canvas geometry (card
// positions, wires, zoom). Pure functions, no DOM, so `bun test` can load
// it. Bounds and rules follow the TUI's GraphData
// (apps/tui/src/model/graph.rs).
(function (root) {
  'use strict';

  const MAX_NODES = 256;
  const MAX_THINKING_STEPS = 100;
  const MAX_TOOL_CALLS = 100;
  const MAX_TIMELINE = 300;
  // The text a node's timeline holds (UTF-8 bytes), as the Rust graph
  // bounds it.
  const MAX_TIMELINE_BYTES = 256 * 1024;
  // Sessions whose turns the graph remembers; the oldest is forgotten first.
  const MAX_SESSION_TURNS = 256;
  const TURN_OUTCOMES = ['completed', 'failed', 'interrupted'];

  // Card geometry, shared with the CSS in index.html.
  const CARD_WIDTH = 240;
  const CARD_HEIGHT = 140;
  const CARD_HEADER = 36;
  const PORT_ROW = 28;
  const COLUMN_GAP = 96;
  const ROW_GAP = 32;

  const MIN_SCALE = 0.25;
  const MAX_SCALE = 2;

  const MESSAGE_ROLES = ['task', 'assistant', 'human'];
  const CONTROL_MODES = ['running', 'interrupting', 'paused', 'controlled', 'awaiting'];
  // An agent's execution lifecycle (ADR-0014), as `AgentLifecycleChanged`
  // and a card's `lifecycle` spell it.
  const LIFECYCLE_STATES = [
    'created', 'ready', 'running', 'waiting', 'suspended', 'resuming', 'completed', 'failed', 'cancelled',
    'archived',
  ];
  const APPROVAL_STATES = ['pending', 'approved', 'denied'];
  // Task states (`TaskState` names) that are not settled yet.
  const ACTIVE_TASK_STATES = ['Pending', 'Queued', 'Running', 'Retry', 'Suspended'];

  // `turns`: what the `ChatTurn*` events said about each session, in the
  // order first seen: `{ session, running, last, awaiting }` (`awaiting`:
  // the tool whose call the running turn waits for a human to approve).
  function createGraph() {
    return { nodes: [], turns: [] };
  }

  function sessionTurns(graph, session) {
    let entry = graph.turns.find(turns => turns.session === session);
    if (!entry) {
      if (graph.turns.length === MAX_SESSION_TURNS) graph.turns.shift();
      entry = { session, running: null, last: null, awaiting: null };
      graph.turns.push(entry);
    }
    return entry;
  }

  // A session's chat turn started, waits for an approval (or no longer
  // does), or ended. An end for an older turn leaves a newer one running,
  // and an older turn's wait does not mark it; a replay that starts
  // mid-turn still records how the turn ended. Mirrors `AgentGraph::apply`.
  function applyTurn(graph, eventName, payload) {
    if (!payload || typeof payload !== 'object') return false;
    if (!isText(payload.session) || payload.session === '' || !isText(payload.turn_id)) return false;
    if (eventName === 'ChatTurnStarted') {
      const turns = sessionTurns(graph, payload.session);
      if (turns.running === payload.turn_id) return false;
      turns.running = payload.turn_id;
      turns.awaiting = null;
      return true;
    }
    if (eventName === 'ChatTurnAwaiting') {
      const tool = payload.tool === undefined || payload.tool === null ? null : payload.tool;
      if (tool !== null && !isText(tool)) return false;
      const turns = sessionTurns(graph, payload.session);
      if (turns.running !== null && turns.running !== payload.turn_id) return false;
      if (turns.awaiting === tool) return false;
      turns.awaiting = tool;
      return true;
    }
    if (!TURN_OUTCOMES.includes(payload.outcome)) return false;
    const turns = sessionTurns(graph, payload.session);
    if (turns.running === payload.turn_id) turns.running = null;
    turns.last = payload.outcome;
    turns.awaiting = null;
    return true;
  }

  // Event task ids are bare UUIDs; the task API prefixes them with `task-`.
  function bareTaskId(id) {
    if (id === null || id === undefined) return null;
    const value = String(id);
    return value.startsWith('task-') ? value.slice('task-'.length) : value;
  }

  // A card names an agent as `agent-<uuid>`, an event by the bare uuid; the
  // graph keys agents by the bare one.
  function bareAgentId(id) {
    const value = String(id);
    return value.startsWith('agent-') ? value.slice('agent-'.length) : value;
  }

  function sameTask(a, b) {
    return bareTaskId(a) === bareTaskId(b);
  }

  function isText(value) {
    return typeof value === 'string';
  }

  function findNode(graph, id) {
    return graph.nodes.find(node => node.id === id);
  }

  function pushBounded(list, item, max) {
    if (list.length === max) list.shift();
    list.push(item);
  }

  const utf8 = new TextEncoder();
  function textBytes(entry) {
    return ['text', 'tool', 'args', 'result', 'callId']
      .reduce((sum, key) => sum + (isText(entry[key]) ? utf8.encode(entry[key]).length : 0), 0);
  }

  // Appends to a node's timeline, dropping the oldest entries to stay within
  // MAX_TIMELINE entries and MAX_TIMELINE_BYTES of text; the newest entry and
  // the task prompt (which names the worker) always stay.
  function pushTimeline(node, entry) {
    node.timelineBytes = (node.timelineBytes || 0) + textBytes(entry);
    node.timeline.push(entry);
    while (node.timeline.length > MAX_TIMELINE || node.timelineBytes > MAX_TIMELINE_BYTES) {
      const oldest = node.timeline.findIndex((item, at) =>
        at < node.timeline.length - 1 && !(item.kind === 'message' && item.role === 'task'));
      if (oldest < 0) break;
      node.timelineBytes -= textBytes(node.timeline.splice(oldest, 1)[0]);
    }
  }

  // An agent event moves a node to the state it reports, unless the node
  // settled: a worker can report a step after its task ended (a sibling's
  // failure ends the task mid-turn), and that step is history, not a restart.
  function advance(node, state) {
    if (node.state !== 'done' && node.state !== 'failed') node.state = state;
  }

  // A task's end settles its nodes: a coordinator never gets an output event,
  // and a worker's output does not say whether its task then failed.
  function settleTask(graph, payload, failed, cursor = Infinity) {
    if (!Array.isArray(payload) || !isText(payload[0])) return false;
    const taskId = bareTaskId(payload[0]);
    let changed = false;
    for (const node of graph.nodes) {
      if (node.taskId !== taskId || node.state === 'failed' || node.freshFrom > cursor) continue;
      node.state = failed ? 'failed' : 'done';
      pushTimeline(node, { kind: 'state', state: node.state });
      changed = true;
    }
    return changed;
  }

  // Applies one event; returns whether the graph changed. Malformed payloads
  // and events for unknown nodes are ignored.
  // A model call's tokens, as `LlmUsage::legacy_total` counts them.
  function usageTotal(usage) {
    if (!usage || typeof usage !== 'object') return 0;
    if (Number.isFinite(usage.total_tokens)) return usage.total_tokens;
    return ['input_tokens', 'output_tokens', 'reasoning_tokens']
      .reduce((sum, key) => sum + (Number.isFinite(usage[key]) ? usage[key] : 0), 0);
  }

  // What an agent's model calls cost: the worker reports each call and its
  // finished run.
  function applyMetrics(graph, eventName, payload) {
    const node = payload && isText(payload.agent_id) ? findNode(graph, payload.agent_id) : null;
    if (!node) return false;
    const metrics = node.metrics;
    if (eventName === 'LLMCallCompleted') {
      const usage = payload.telemetry && payload.telemetry.usage;
      metrics.modelCalls += 1;
      metrics.tokens += usageTotal(usage);
      if (usage && usage.status === 'estimated') metrics.estimated = true;
      return true;
    }
    // Set, not added: the total covers the calls already added, and older
    // daemons report each run twice.
    if (Number.isFinite(payload.token_usage)) metrics.tokens = Math.max(metrics.tokens, payload.token_usage);
    if (Number.isFinite(payload.latency_ms)) metrics.runMs = payload.latency_ms;
    metrics.model = isText(payload.model) && payload.model ? payload.model : null;
    return true;
  }

  function applyEvent(graph, eventName, payload) {
    if (eventName === 'LLMCallCompleted' || eventName === 'AIThinkCompleted') {
      return applyMetrics(graph, eventName, payload);
    }
    if (eventName === 'ChatTurnStarted' || eventName === 'ChatTurnAwaiting'
        || eventName === 'ChatTurnEnded') {
      return applyTurn(graph, eventName, payload);
    }
    if (eventName === 'TaskFailed') return settleTask(graph, payload, true);
    if (eventName === 'TaskCompleted') {
      const result = Array.isArray(payload) ? payload[1] : null;
      const failed = !result || typeof result !== 'object' || !('Ok' in result);
      return settleTask(graph, payload, failed);
    }
    if (!payload || typeof payload !== 'object' || !isText(payload.id)) return false;
    if (eventName === 'AgentNodeSpawned') {
      if (findNode(graph, payload.id)) return false;
      if (graph.nodes.length === MAX_NODES) {
        // The oldest settled node goes first, so a live agent stays.
        const settled = graph.nodes.findIndex(node => node.state === 'done' || node.state === 'failed');
        graph.nodes.splice(Math.max(settled, 0), 1);
      }
      graph.nodes.push({
        id: payload.id,
        parentId: isText(payload.parent_id) ? payload.parent_id : null,
        label: isText(payload.label) ? payload.label : '',
        taskId: bareTaskId(payload.task_id),
        state: 'thinking',
        // Its execution lifecycle since it spawned; `waiting` is a parent
        // paused on its sub-agents.
        lifecycle: null,
        thinkingSteps: [],
        toolCalls: [],
        output: null,
        // Everything the agent did, in order, for the agent pane.
        timeline: [],
        // Workers publish their task prompt; only they read steering.
        steerable: false,
        control: 'running',
        metrics: { modelCalls: 0, tokens: 0, estimated: false, model: null, runMs: null },
        timelineBytes: 0,
        // What the daemon's snapshot said, until the timeline holds it.
        seed: null,
        // Whether the timeline lacks what happened before the snapshot.
        partial: false,
        // Events before this cursor are already in the node (applyEventAt).
        freshFrom: 0,
      });
      return true;
    }
    const node = findNode(graph, payload.id);
    if (!node) return false;
    switch (eventName) {
      case 'AgentNodeThinking': {
        if (!isText(payload.step)) return false;
        advance(node, 'thinking');
        pushBounded(node.thinkingSteps, payload.step, MAX_THINKING_STEPS);
        // A turn without reasoning repeats its content as the step.
        const last = node.timeline[node.timeline.length - 1];
        const repeat = last && last.kind === 'message' && last.role === 'assistant' && last.text === payload.step;
        if (!repeat) pushTimeline(node, { kind: 'thinking', text: payload.step });
        return true;
      }
      case 'AgentNodeMessage':
        if (!isText(payload.content) || !MESSAGE_ROLES.includes(payload.role)) return false;
        if (payload.role === 'task') node.steerable = true;
        pushTimeline(node, { kind: 'message', role: payload.role, text: payload.content });
        return true;
      case 'AgentNodeControl':
        if (!CONTROL_MODES.includes(payload.mode)) return false;
        node.control = payload.mode;
        pushTimeline(node, { kind: 'control', mode: payload.mode });
        return true;
      case 'AgentNodeApproval': {
        if (!isText(payload.call_id) || !APPROVAL_STATES.includes(payload.state)) return false;
        if (node.seed && node.seed.approval === payload.call_id) node.seed.approval = null;
        const entry = node.timeline.find(item => item.kind === 'approval' && item.callId === payload.call_id);
        if (entry) {
          entry.state = payload.state;
        } else {
          pushTimeline(node, {
            kind: 'approval',
            callId: payload.call_id,
            tool: isText(payload.tool) ? payload.tool : '',
            args: isText(payload.args) ? payload.args : '',
            state: payload.state,
          });
        }
        return true;
      }
      case 'AgentNodeToolCall': {
        if (!isText(payload.tool)) return false;
        advance(node, 'tool');
        const call = {
          tool: payload.tool,
          args: isText(payload.args) ? payload.args : '',
          result: isText(payload.result) ? payload.result : '',
        };
        pushBounded(node.toolCalls, call, MAX_TOOL_CALLS);
        pushTimeline(node, { kind: 'tool', ...call });
        return true;
      }
      case 'AgentLifecycleChanged':
        if (!LIFECYCLE_STATES.includes(payload.to) || node.lifecycle === payload.to) return false;
        node.lifecycle = payload.to;
        return true;
      case 'AgentNodeOutput':
        if (!isText(payload.summary)) return false;
        advance(node, 'done');
        node.output = payload.summary;
        pushTimeline(node, { kind: 'output', text: payload.summary });
        return true;
      default:
        return false;
    }
  }

  // The nodes of one task plus their descendants, which a coordinator's
  // children are: each child runs as a task of its own.
  function taskNodes(graph, taskId) {
    return withDescendants(graph, graph.nodes.filter(node => sameTask(node.taskId, taskId)));
  }

  function sessionRootId(session) {
    return 'session:' + session;
  }

  function sessionRoot(session) {
    return {
      id: sessionRootId(session),
      kind: 'session',
      session,
      title: '',
      firstAt: null,
      taskIds: [],
      active: false,
      turnRunning: false,
      lastTurn: null,
      awaitingApproval: null,
      state: 'idle',
    };
  }

  // What a session's chat agent is doing: a wait for an approval first,
  // then a running turn, then open work, then how its last turn ended.
  // Mirrors `SessionRoot::state` in crates/graph.
  function rootState(root) {
    if (root.awaitingApproval !== null && root.awaitingApproval !== undefined) {
      return 'waiting for approval';
    }
    if (root.turnRunning) return 'turn running';
    if (root.active) return 'working';
    if (root.lastTurn === 'failed') return 'turn failed';
    if (root.lastTurn === 'interrupted') return 'interrupted';
    return 'idle';
  }

  // The chat sessions the task list or a turn names, each the root card of
  // its graph (ADR-0012): those with tasks oldest first, titled by their
  // first delegated task and active while any of their tasks is; then those
  // known only from `graph`'s turns, as first seen.
  function sessions(tasks, graph) {
    const bySession = new Map();
    for (const task of tasks || []) {
      if (!task || !isText(task.session) || task.session === '') continue;
      let entry = bySession.get(task.session);
      if (!entry) {
        entry = sessionRoot(task.session);
        bySession.set(task.session, entry);
      }
      entry.taskIds.push(bareTaskId(task.id));
      if (ACTIVE_TASK_STATES.includes(task.state)) entry.active = true;
      const delegated = !task.parent_id;
      const created = isText(task.created_at) ? task.created_at : '';
      if (delegated && (entry.firstAt === null || created < entry.firstAt)) {
        entry.firstAt = created;
        entry.title = isText(task.description) ? task.description : '';
      }
    }
    const list = Array.from(bySession.values()).sort((a, b) => (a.firstAt || '').localeCompare(b.firstAt || ''));
    for (const turns of (graph && graph.turns) || []) {
      let entry = bySession.get(turns.session);
      if (!entry) {
        entry = sessionRoot(turns.session);
        bySession.set(turns.session, entry);
        list.push(entry);
      }
      entry.turnRunning = turns.running !== null;
      entry.lastTurn = turns.last;
      entry.awaitingApproval = turns.awaiting === undefined ? null : turns.awaiting;
    }
    for (const entry of list) entry.state = rootState(entry);
    return list;
  }

  // The nodes a scope shows, each with the parent its card hangs from: the
  // agent that spawned it, else its task's session root. Scopes: null for
  // every agent (grouped under one root per session), a task id for that
  // task's agents, or `{ session }` for one session's graph.
  function scopeEntries(graph, scope, tasks) {
    const roots = sessions(tasks, graph);
    const sessionOfTask = new Map();
    for (const root of roots) {
      for (const taskId of root.taskIds) sessionOfTask.set(taskId, root);
    }
    let nodes;
    let shownRoots;
    if (scope !== null && typeof scope === 'object' && isText(scope.session)) {
      const own = graph.nodes.filter(node => {
        const root = sessionOfTask.get(node.taskId);
        return root && root.session === scope.session;
      });
      nodes = withDescendants(graph, own);
      const root = roots.find(entry => entry.session === scope.session);
      shownRoots = [root || sessionRoot(scope.session)];
    } else if (scope == null) {
      nodes = graph.nodes.slice();
      shownRoots = roots.filter(root => nodes.some(node => sessionOfTask.get(node.taskId) === root));
    } else {
      nodes = taskNodes(graph, scope);
      shownRoots = [];
    }
    const nodeIds = new Set(nodes.map(node => node.id));
    const rootIds = new Set(shownRoots.map(root => root.id));
    const entries = shownRoots.map(root => ({ node: root, parentId: null }));
    for (const node of nodes) {
      let parentId = null;
      if (node.parentId && node.parentId !== node.id && nodeIds.has(node.parentId)) {
        parentId = node.parentId;
      } else {
        const root = sessionOfTask.get(node.taskId);
        if (root && rootIds.has(root.id)) parentId = root.id;
      }
      entries.push({ node, parentId });
    }
    return entries;
  }

  function withDescendants(graph, own) {
    const shown = new Set(own.map(node => node.id));
    let grew = shown.size > 0;
    while (grew) {
      grew = false;
      for (const node of graph.nodes) {
        if (!shown.has(node.id) && node.parentId && shown.has(node.parentId)) {
          shown.add(node.id);
          grew = true;
        }
      }
    }
    return graph.nodes.filter(node => shown.has(node.id));
  }

  // Positions a scope's cards (see `scopeEntries`) as a tidy tree that grows
  // to the right: leaves take one row each in spawn order, a parent is
  // centred beside its children. A card whose parent is not shown is a root.
  function layout(graph, scope, tasks) {
    const entries = scopeEntries(graph, scope === undefined ? null : scope, tasks);
    const visible = entries.map(entry => entry.node);
    const parentOf = new Map(entries.map(entry => [entry.node.id, entry.parentId]));
    const children = new Map(visible.map(node => [node.id, []]));
    const roots = [];
    for (const node of visible) {
      const parentId = parentOf.get(node.id);
      if (parentId) {
        children.get(parentId).push(node);
      } else {
        roots.push(node);
      }
    }

    const placed = [];
    const edges = [];
    const seen = new Set();
    let nextRow = 0;

    // Returns the node's row centre; `seen` breaks parent cycles, whose
    // members no root reaches and which are laid out as roots below.
    function place(node, depth) {
      seen.add(node.id);
      const kids = children.get(node.id).filter(kid => !seen.has(kid.id));
      kids.forEach(kid => seen.add(kid.id));
      let row;
      if (kids.length === 0) {
        row = nextRow;
        nextRow += 1;
      } else {
        const rows = kids.map(kid => {
          edges.push({ from: node.id, to: kid.id });
          return place(kid, depth + 1);
        });
        row = (rows[0] + rows[rows.length - 1]) / 2;
      }
      placed.push({
        node,
        x: depth * (CARD_WIDTH + COLUMN_GAP),
        y: row * (CARD_HEIGHT + ROW_GAP),
      });
      return row;
    }

    for (const node of roots) place(node, 0);
    for (const node of visible) {
      if (!seen.has(node.id)) place(node, 0);
    }

    const order = new Map(visible.map((node, index) => [node.id, index]));
    placed.sort((a, b) => order.get(a.node.id) - order.get(b.node.id));
    return { nodes: placed, edges };
  }

  // Card positions for a layout: a card the user placed keeps its place, a
  // new card takes its layout position.
  function placeCards(view, saved) {
    const positions = new Map();
    for (const { node, x, y } of view.nodes) {
      const kept = saved && saved[node.id];
      positions.set(node.id, kept && Number.isFinite(kept.x) && Number.isFinite(kept.y)
        ? { x: kept.x, y: kept.y }
        : { x, y });
    }
    return positions;
  }

  // Where a wire leaves its parent (the `spawn` port, right edge) and enters
  // the child (the `parent` port, left edge). A collapsed card keeps its
  // ports on the header.
  function portY(collapsed) {
    return collapsed ? CARD_HEADER / 2 : CARD_HEADER + PORT_ROW / 2;
  }

  function wireEnds(parentPos, childPos, parentCollapsed, childCollapsed) {
    return {
      from: { x: parentPos.x + CARD_WIDTH, y: parentPos.y + portY(parentCollapsed) },
      to: { x: childPos.x, y: childPos.y + portY(childCollapsed) },
    };
  }

  // A cubic curve that leaves and enters horizontally, and its midpoint.
  function wirePath(from, to) {
    const reach = Math.max(48, Math.abs(to.x - from.x) / 2);
    const c1 = { x: from.x + reach, y: from.y };
    const c2 = { x: to.x - reach, y: to.y };
    const mid = {
      x: 0.125 * from.x + 0.375 * c1.x + 0.375 * c2.x + 0.125 * to.x,
      y: 0.125 * from.y + 0.375 * c1.y + 0.375 * c2.y + 0.125 * to.y,
    };
    return { d: `M${from.x},${from.y} C${c1.x},${c1.y} ${c2.x},${c2.y} ${to.x},${to.y}`, mid };
  }

  function clampScale(scale) {
    return Math.min(MAX_SCALE, Math.max(MIN_SCALE, scale));
  }

  // Zooms `view` ({x, y, scale}: screen = world * scale + pan) by `factor`,
  // keeping the world point under the screen point (px, py) in place.
  function zoomAt(view, factor, px, py) {
    const scale = clampScale(view.scale * factor);
    const worldX = (px - view.x) / view.scale;
    const worldY = (py - view.y) / view.scale;
    return { x: px - worldX * scale, y: py - worldY * scale, scale };
  }

  // The view that shows every card in a viewport, never above 1:1.
  function fitView(positions, width, height, padding = 32) {
    if (positions.size === 0 || width <= 0 || height <= 0) return { x: padding, y: padding, scale: 1 };
    let minX = Infinity; let minY = Infinity; let maxX = -Infinity; let maxY = -Infinity;
    for (const { x, y } of positions.values()) {
      minX = Math.min(minX, x);
      minY = Math.min(minY, y);
      maxX = Math.max(maxX, x + CARD_WIDTH);
      maxY = Math.max(maxY, y + CARD_HEIGHT);
    }
    const scale = clampScale(Math.min(
      1,
      (width - padding * 2) / (maxX - minX),
      (height - padding * 2) / (maxY - minY),
    ));
    return {
      x: (width - (maxX - minX) * scale) / 2 - minX * scale,
      y: (height - (maxY - minY) * scale) / 2 - minY * scale,
      scale,
    };
  }

  // What a human can do with an agent now: the controls to offer, and the
  // tool calls waiting for a decision. A coordinator never publishes a task
  // prompt, so it is not steerable; a finished agent reads nothing.
  function steerActions(node) {
    if (!node || !node.steerable) return { actions: [], pending: [], reason: 'not-steerable' };
    if (node.state === 'done' || node.state === 'failed') return { actions: [], pending: [], reason: 'finished' };
    const byMode = {
      running: ['ask', 'interrupt', 'take_control'],
      interrupting: ['ask', 'take_control', 'release'],
      paused: ['ask', 'take_control', 'release'],
      controlled: ['ask', 'release'],
      awaiting: ['ask', 'release'],
    };
    let pending = node.timeline.filter(entry => entry.kind === 'approval' && entry.state === 'pending');
    if (pending.length === 0 && node.seed && node.seed.approval) {
      pending = [{ kind: 'approval', callId: node.seed.approval, tool: '', args: '', state: 'pending' }];
    }
    return { actions: byMode[node.control] || byMode.running, pending, reason: null };
  }

  // The timeline as the agent pane shows it: the parts of the task prompt
  // merge into one entry, and switching between working and waiting under
  // control is left to the pane's footer and approval cards.
  function paneEntries(timeline) {
    const entries = [];
    let control = 'running';
    const underControl = mode => mode === 'controlled' || mode === 'awaiting';
    for (const entry of timeline) {
      const previous = entries[entries.length - 1];
      const isTask = item => item && item.kind === 'message' && item.role === 'task';
      if (isTask(entry) && isTask(previous)) {
        entries[entries.length - 1] = { ...previous, text: previous.text + '\n\n' + entry.text, parts: (previous.parts || 1) + 1 };
        continue;
      }
      if (entry.kind === 'control') {
        const wasControlled = underControl(control);
        control = entry.mode;
        if (underControl(entry.mode)) {
          // Entering control reads as one line, however it was entered.
          if (!wasControlled) entries.push({ kind: 'control', mode: 'controlled' });
          continue;
        }
      }
      entries.push(entry);
    }
    return entries;
  }

  // Orders task summaries so each child follows its parent, paired with its
  // depth; a task whose parent is not listed is a root. Mirrors
  // `koteli_protocol::task_tree`.
  function taskTree(tasks) {
    const ids = new Set(tasks.map(task => task.id));
    const children = new Map();
    const roots = [];
    for (const task of tasks) {
      const parent = task.parent_id;
      if (parent && parent !== task.id && ids.has(parent)) {
        if (!children.has(parent)) children.set(parent, []);
        children.get(parent).push(task);
      } else {
        roots.push(task);
      }
    }
    const ordered = [];
    const seen = new Set();
    const stack = roots.slice().reverse().map(task => [0, task]);
    while (stack.length) {
      const [depth, task] = stack.pop();
      if (seen.has(task.id)) continue;
      seen.add(task.id);
      ordered.push({ depth, task });
      const kids = children.get(task.id) || [];
      for (let i = kids.length - 1; i >= 0; i -= 1) stack.push([depth + 1, kids[i]]);
    }
    for (const task of tasks) {
      if (!seen.has(task.id)) {
        seen.add(task.id);
        ordered.push({ depth: 0, task });
      }
    }
    return ordered;
  }

  // A task's session for a list: its first eight characters, or none.
  function sessionLabel(task) {
    return task && typeof task.session === 'string' ? task.session.slice(0, 8) : '';
  }

  // Cuts from the middle: sibling workers share the parent's description and
  // differ at the end, where their target is.
  function middleTruncate(text, max) {
    if (text.length <= max) return text;
    const keep = max - 1;
    return text.slice(0, Math.ceil(keep / 2)) + '…' + text.slice(text.length - Math.floor(keep / 2));
  }

  // A token count in at most four characters: 830, 1.2k, 45k, 1.2M.
  function formatTokens(tokens) {
    const scaled = (unit, suffix) => {
      if (tokens >= unit * 10) return `${Math.floor(tokens / unit)}${suffix}`;
      const tenths = Math.floor(tokens * 10 / unit);
      return tenths % 10 === 0 ? `${tenths / 10}${suffix}` : `${Math.floor(tenths / 10)}.${tenths % 10}${suffix}`;
    };
    if (tokens < 1000) return String(tokens);
    if (tokens < 1000000) return scaled(1000, 'k');
    return scaled(1000000, 'M');
  }

  // A run's wall time: 850ms, 4.1s, 2m 05s.
  function formatDuration(ms) {
    if (ms < 1000) return `${ms}ms`;
    if (ms < 60000) return `${Math.floor(ms / 1000)}.${Math.floor(ms % 1000 / 100)}s`;
    return `${Math.floor(ms / 60000)}m ${String(Math.floor(ms % 60000 / 1000)).padStart(2, '0')}s`;
  }

  function metricsTokens(metrics) {
    return (metrics.estimated ? '~' : '') + formatTokens(metrics.tokens);
  }

  function hasUsage(node) {
    return Boolean(node && node.metrics && (node.metrics.modelCalls > 0 || node.metrics.tokens > 0));
  }

  // The card's line, `1.2k tok · 4.1s`; null for an agent that called no
  // model, as a coordinator does.
  function metricsSummary(node) {
    if (!hasUsage(node)) return null;
    const metrics = node.metrics;
    return `${metricsTokens(metrics)} tok` + (metrics.runMs !== null ? ` · ${formatDuration(metrics.runMs)}` : '');
  }

  // The pane's line, `2 model calls · 1.2k tokens · gpt-x · 4.1s`.
  function metricsDetail(node) {
    if (!hasUsage(node)) return null;
    const metrics = node.metrics;
    const parts = [
      `${metrics.modelCalls} model ${metrics.modelCalls === 1 ? 'call' : 'calls'}`,
      `${metricsTokens(metrics)} tokens`,
    ];
    if (metrics.model) parts.push(metrics.model);
    if (metrics.runMs !== null) parts.push(formatDuration(metrics.runMs));
    return parts.join(' · ');
  }

  // --- the daemon's graph ---------------------------------------------------
  // Mirrors `crates/graph/src/snapshot.rs`: a page starts from
  // `GET /api/graph` and goes on with the events from its `next_cursor`.

  const WIRE_STATES = { thinking: 'thinking', tool_calling: 'tool', completed: 'done', failed: 'failed' };

  function wireMetrics(metrics) {
    const m = metrics || {};
    return {
      modelCalls: Number.isFinite(m.model_calls) ? m.model_calls : 0,
      tokens: Number.isFinite(m.tokens) ? m.tokens : 0,
      estimated: m.estimated === true,
      model: isText(m.model) && m.model ? m.model : null,
      runMs: Number.isFinite(m.run_ms) ? m.run_ms : null,
    };
  }

  function cardFields(node, card) {
    node.state = WIRE_STATES[card.state] || 'thinking';
    node.lifecycle = LIFECYCLE_STATES.includes(card.lifecycle) ? card.lifecycle : null;
    node.control = CONTROL_MODES.includes(card.control) ? card.control : 'running';
    node.steerable = card.steerable === true;
    node.metrics = wireMetrics(card.metrics);
  }

  // Replaces the graph's agents and turns with a daemon snapshot. Cards
  // carry no timeline, so each node stays partial until loadDetail.
  function loadSnapshot(graph, snapshot) {
    const cursor = Number.isFinite(snapshot.next_cursor) ? snapshot.next_cursor : 0;
    graph.nodes = (Array.isArray(snapshot.nodes) ? snapshot.nodes : [])
      .filter(card => card && isText(card.id))
      .slice(-MAX_NODES)
      .map(card => {
        const node = {
          id: bareAgentId(card.id),
          parentId: isText(card.parent_id) ? bareAgentId(card.parent_id) : null,
          label: isText(card.label) ? card.label : '',
          taskId: bareTaskId(card.task_id),
          thinkingSteps: [],
          toolCalls: [],
          output: null,
          timeline: [],
          timelineBytes: 0,
          seed: {
            line: isText(card.latest_line) ? card.latest_line : null,
            approval: isText(card.pending_approval) ? card.pending_approval : null,
            steps: Number.isFinite(card.steps) ? card.steps : 0,
            tools: Number.isFinite(card.tool_calls) ? card.tool_calls : 0,
          },
          partial: true,
          freshFrom: cursor,
        };
        cardFields(node, card);
        return node;
      });
    graph.turns = (Array.isArray(snapshot.sessions) ? snapshot.sessions : [])
      .filter(session => session && isText(session.session)
        && (isText(session.running_turn) || TURN_OUTCOMES.includes(session.last_turn)))
      .slice(-MAX_SESSION_TURNS)
      .map(session => ({
        session: session.session,
        running: isText(session.running_turn) ? session.running_turn : null,
        last: TURN_OUTCOMES.includes(session.last_turn) ? session.last_turn : null,
        awaiting: isText(session.running_turn) && isText(session.awaiting_approval)
          ? session.awaiting_approval : null,
      }));
  }

  // The agent an event updates, for the events about one node.
  function eventAgent(eventName, payload) {
    if (!payload || typeof payload !== 'object') return null;
    if (eventName === 'LLMCallCompleted' || eventName === 'AIThinkCompleted') {
      return isText(payload.agent_id) ? payload.agent_id : null;
    }
    return (eventName.startsWith('AgentNode') || eventName === 'AgentLifecycleChanged') && isText(payload.id)
      ? payload.id
      : null;
  }

  // applyEvent for the event at `cursor`, except to a node that already holds
  // it: one loaded with loadDetail reflects every event before its cursor.
  function applyEventAt(graph, eventName, payload, cursor) {
    const agent = eventAgent(eventName, payload);
    const node = agent ? findNode(graph, agent) : null;
    if (node && node.freshFrom > cursor) return false;
    if (eventName === 'TaskFailed') return settleTask(graph, payload, true, cursor);
    if (eventName === 'TaskCompleted') {
      const result = Array.isArray(payload) ? payload[1] : null;
      const failed = !result || typeof result !== 'object' || !('Ok' in result);
      return settleTask(graph, payload, failed, cursor);
    }
    return applyEvent(graph, eventName, payload);
  }

  function wireEntry(entry) {
    if (!entry || typeof entry !== 'object') return null;
    switch (entry.kind) {
      case 'thinking':
      case 'output':
        return isText(entry.text) ? { kind: entry.kind, text: entry.text } : null;
      case 'tool':
        return { kind: 'tool', tool: entry.tool || '', args: entry.args || '', result: entry.result || '' };
      case 'message':
        return MESSAGE_ROLES.includes(entry.role) && isText(entry.text)
          ? { kind: 'message', role: entry.role, text: entry.text } : null;
      case 'control':
        return CONTROL_MODES.includes(entry.mode) ? { kind: 'control', mode: entry.mode } : null;
      case 'approval':
        return APPROVAL_STATES.includes(entry.state) ? {
          kind: 'approval', callId: entry.call_id || '', tool: entry.tool || '', args: entry.args || '',
          state: entry.state,
        } : null;
      case 'settled':
        return { kind: 'state', state: entry.failed ? 'failed' : 'done' };
      default:
        return null;
    }
  }

  // Replaces a node with the daemon's detail of it (`GET
  // /api/graph/nodes/{id}`), then applies `later`, the events
  // ({ cursor, name, payload }) that arrived while the detail was on its
  // way, to that node alone: those before the detail's cursor are already
  // in it. Returns whether the graph has the node.
  function loadDetail(graph, detail, later = []) {
    if (!detail || !detail.card || !isText(detail.card.id)) return false;
    const node = findNode(graph, bareAgentId(detail.card.id));
    if (!node) return false;
    const card = detail.card;
    cardFields(node, card);
    node.timeline = [];
    node.timelineBytes = 0;
    node.thinkingSteps = [];
    node.toolCalls = [];
    node.output = null;
    for (const wire of Array.isArray(detail.timeline) ? detail.timeline : []) {
      const entry = wireEntry(wire);
      if (!entry) continue;
      if (entry.kind === 'thinking') pushBounded(node.thinkingSteps, entry.text, MAX_THINKING_STEPS);
      if (entry.kind === 'tool') {
        pushBounded(node.toolCalls, { tool: entry.tool, args: entry.args, result: entry.result }, MAX_TOOL_CALLS);
      }
      if (entry.kind === 'output') node.output = entry.text;
      pushTimeline(node, entry);
    }
    // WHY: a step that repeats the turn's content is left out of the
    // timeline, so the newest step and the counts come from the card.
    const line = isText(card.latest_line) ? card.latest_line : null;
    if (node.output === null && line !== null && node.thinkingSteps[node.thinkingSteps.length - 1] !== line) {
      pushBounded(node.thinkingSteps, line, MAX_THINKING_STEPS);
    }
    node.seed = {
      line,
      approval: null,
      steps: Math.max(0, (Number.isFinite(card.steps) ? card.steps : 0) - node.thinkingSteps.length),
      tools: Math.max(0, (Number.isFinite(card.tool_calls) ? card.tool_calls : 0) - node.toolCalls.length),
    };
    node.partial = false;
    node.freshFrom = Number.isFinite(detail.next_cursor) ? detail.next_cursor : 0;
    const solo = { nodes: [node], turns: [] };
    for (const event of later) applyEventAt(solo, event.name, event.payload, event.cursor);
    return true;
  }

  // The card body: the output, else the newest step, else what the
  // snapshot said.
  function latestLine(node) {
    if (node.output !== null) return node.output;
    const step = node.thinkingSteps[node.thinkingSteps.length - 1];
    if (step !== undefined) return step;
    return node.seed ? node.seed.line : null;
  }

  function stepCount(node) {
    return Math.min(MAX_THINKING_STEPS, node.thinkingSteps.length + (node.seed ? node.seed.steps : 0));
  }

  function toolCount(node) {
    return Math.min(MAX_TOOL_CALLS, node.toolCalls.length + (node.seed ? node.seed.tools : 0));
  }

  // A layout's cards in reading order: each root, then each child's subtree
  // from the top, so keyboard focus walks the tree as it is drawn.
  function treeOrder(view) {
    const kids = new Map(view.nodes.map(placed => [placed.node.id, []]));
    const targets = new Set();
    for (const edge of view.edges) {
      if (!kids.has(edge.from) || !kids.has(edge.to)) continue;
      kids.get(edge.from).push(edge.to);
      targets.add(edge.to);
    }
    const order = [];
    const seen = new Set();
    const walk = id => {
      if (seen.has(id)) return;
      seen.add(id);
      order.push(id);
      for (const kid of kids.get(id)) walk(kid);
    };
    for (const placed of view.nodes) {
      if (!targets.has(placed.node.id)) walk(placed.node.id);
    }
    for (const placed of view.nodes) walk(placed.node.id);
    return order;
  }

  function waitingForHuman(node) {
    return node.state !== 'done' && node.state !== 'failed'
      && (node.control === 'paused' || node.control === 'awaiting');
  }

  // Whether the agent is paused until its sub-agents end.
  function waitsForSubAgents(node) {
    return node.state !== 'done' && node.state !== 'failed' && node.lifecycle === 'waiting';
  }

  // The agents that started to wait for a human since the last call.
  // `waiting` holds the ids that waited then and is brought up to date, so
  // a wait is reported once however long it lasts.
  function newWaits(graph, waiting) {
    const now = graph.nodes.filter(waitingForHuman);
    const fresh = now.filter(node => !waiting.has(node.id));
    waiting.clear();
    for (const node of now) waiting.add(node.id);
    return fresh;
  }

  const api = {
    MAX_NODES, MAX_THINKING_STEPS, MAX_TOOL_CALLS, MAX_TIMELINE, MAX_TIMELINE_BYTES,
    loadSnapshot, applyEventAt, loadDetail, latestLine, stepCount, toolCount,
    treeOrder, waitingForHuman, waitsForSubAgents, newWaits,
    CARD_WIDTH, CARD_HEIGHT, CARD_HEADER, PORT_ROW, MIN_SCALE, MAX_SCALE,
    createGraph, applyEvent, layout, sameTask, bareTaskId,
    placeCards, wireEnds, wirePath, zoomAt, fitView, clampScale, middleTruncate, steerActions,
    paneEntries, taskTree, sessionLabel, sessions, sessionRootId, rootState, ACTIVE_TASK_STATES,
    MAX_SESSION_TURNS,
    formatTokens, formatDuration, metricsSummary, metricsDetail,
  };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  root.KoteliGraph = api;
})(typeof globalThis !== 'undefined' ? globalThis : this);
