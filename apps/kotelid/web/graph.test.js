// Run with `bun test apps/kotelid/web/`.
import { describe, expect, test } from 'bun:test';
import KoteliGraph from './graph.js';

const { createGraph, applyEvent, layout, MAX_NODES, MAX_THINKING_STEPS } = KoteliGraph;

const TASK_A = '11111111-1111-1111-1111-111111111111';
const TASK_B = '22222222-2222-2222-2222-222222222222';

function spawn(graph, id, parentId = null, taskId = TASK_A) {
  return applyEvent(graph, 'AgentNodeSpawned', { id, parent_id: parentId, label: `node ${id}`, task_id: taskId });
}

function position(view, id) {
  return view.nodes.find(placed => placed.node.id === id);
}

describe('applyEvent', () => {
  test('folds a node through thinking, tool, and output', () => {
    const graph = createGraph();
    spawn(graph, 'a');
    expect(graph.nodes[0].state).toBe('thinking');

    applyEvent(graph, 'AgentNodeThinking', { id: 'a', task_id: TASK_A, step: 'plan' });
    applyEvent(graph, 'AgentNodeToolCall', { id: 'a', task_id: TASK_A, tool: 'read_file', args: '{}', result: 'ok' });
    expect(graph.nodes[0].state).toBe('tool');

    applyEvent(graph, 'AgentNodeOutput', { id: 'a', task_id: TASK_A, summary: 'done it' });
    const node = graph.nodes[0];
    expect(node.state).toBe('done');
    expect(node.thinkingSteps).toEqual(['plan']);
    expect(node.toolCalls).toEqual([{ tool: 'read_file', args: '{}', result: 'ok' }]);
    expect(node.output).toBe('done it');
  });

  test('a replayed spawn keeps the first node', () => {
    const graph = createGraph();
    expect(spawn(graph, 'a')).toBe(true);
    applyEvent(graph, 'AgentNodeThinking', { id: 'a', step: 'kept' });
    expect(spawn(graph, 'a')).toBe(false);
    expect(graph.nodes).toHaveLength(1);
    expect(graph.nodes[0].thinkingSteps).toEqual(['kept']);
  });

  test('ignores events for unknown nodes', () => {
    const graph = createGraph();
    expect(applyEvent(graph, 'AgentNodeThinking', { id: 'ghost', step: 'x' })).toBe(false);
    expect(applyEvent(graph, 'AgentNodeOutput', { id: 'ghost', summary: 'x' })).toBe(false);
    expect(graph.nodes).toHaveLength(0);
  });

  test('ignores malformed payloads without throwing', () => {
    const graph = createGraph();
    spawn(graph, 'a');
    for (const payload of [null, undefined, 'a', 42, {}, { id: 7 }]) {
      expect(applyEvent(graph, 'AgentNodeSpawned', payload)).toBe(false);
    }
    expect(applyEvent(graph, 'AgentNodeThinking', { id: 'a', step: null })).toBe(false);
    expect(applyEvent(graph, 'AgentNodeToolCall', { id: 'a' })).toBe(false);
    expect(applyEvent(graph, 'TaskCreated', { id: 'a' })).toBe(false);
    expect(graph.nodes[0].state).toBe('thinking');
  });

  test('a completed task settles its nodes as done', () => {
    const graph = createGraph();
    spawn(graph, 'coordinator', null, TASK_A);
    spawn(graph, 'other', null, TASK_B);
    expect(applyEvent(graph, 'TaskCompleted', [TASK_A, { Ok: null }])).toBe(true);
    expect(graph.nodes.map(node => node.state)).toEqual(['done', 'thinking']);
  });

  test('a failed task marks its nodes failed, even after their output', () => {
    const graph = createGraph();
    spawn(graph, 'worker');
    applyEvent(graph, 'AgentNodeOutput', { id: 'worker', summary: 'wrote it' });
    expect(applyEvent(graph, 'TaskFailed', [TASK_A, { Task: { ValidationFailed: {} } }])).toBe(true);
    expect(graph.nodes[0].state).toBe('failed');

    // A later completion does not hide the failure.
    applyEvent(graph, 'TaskCompleted', [TASK_A, { Ok: null }]);
    expect(graph.nodes[0].state).toBe('failed');
  });

  test('steps after a task ends are history and do not reopen the node', () => {
    const graph = createGraph();
    spawn(graph, 'worker');
    applyEvent(graph, 'AgentNodeMessage', { id: 'worker', role: 'task', content: 'task: tidy' });
    applyEvent(graph, 'TaskFailed', [TASK_A, { Task: { ValidationFailed: {} } }]);

    applyEvent(graph, 'AgentNodeToolCall', { id: 'worker', tool: 'read_file', args: '{}', result: 'error' });
    applyEvent(graph, 'AgentNodeThinking', { id: 'worker', step: 'I read it. Done.' });
    applyEvent(graph, 'AgentNodeOutput', { id: 'worker', summary: 'done' });

    const node = graph.nodes[0];
    expect(node.state).toBe('failed');
    expect(KoteliGraph.steerActions(node).reason).toBe('finished');
    // The late steps are still shown.
    expect(node.toolCalls.length).toBe(1);
    expect(node.output).toBe('done');
  });

  test('a completion carrying an error is a failure', () => {
    const graph = createGraph();
    spawn(graph, 'worker');
    applyEvent(graph, 'TaskCompleted', [TASK_A, { Err: { Task: 'Cancelled' } }]);
    expect(graph.nodes[0].state).toBe('failed');
  });

  test('ignores malformed task events', () => {
    const graph = createGraph();
    spawn(graph, 'worker');
    for (const payload of [null, TASK_A, [], [42], { id: TASK_A }]) {
      expect(applyEvent(graph, 'TaskFailed', payload)).toBe(false);
    }
    expect(graph.nodes[0].state).toBe('thinking');
  });

  test('the node after the limit evicts the oldest', () => {
    const graph = createGraph();
    for (let i = 0; i <= MAX_NODES; i += 1) spawn(graph, `n${i}`);
    expect(graph.nodes).toHaveLength(MAX_NODES);
    expect(graph.nodes[0].id).toBe('n1');
    expect(graph.nodes[MAX_NODES - 1].id).toBe(`n${MAX_NODES}`);
  });

  test('a full graph drops the oldest settled node before a live one', () => {
    const TASK_B = '22222222-2222-2222-2222-222222222222';
    const TASK_C = '33333333-3333-3333-3333-333333333333';
    const graph = createGraph();
    spawn(graph, 'waiting');
    applyEvent(graph, 'AgentNodeControl', { id: 'waiting', mode: 'awaiting' });
    spawn(graph, 'done', null, TASK_B);
    spawn(graph, 'failed', null, TASK_C);
    applyEvent(graph, 'TaskCompleted', [TASK_B, { Ok: null }]);
    applyEvent(graph, 'TaskFailed', [TASK_C, 'broke']);
    expect(graph.nodes.map(node => node.state)).toEqual(['thinking', 'done', 'failed']);
    for (let i = graph.nodes.length; i < MAX_NODES; i += 1) spawn(graph, `live${i}`);

    spawn(graph, 'next1');
    expect(graph.nodes.map(node => node.id)).not.toContain('done');
    spawn(graph, 'next2');
    expect(graph.nodes.map(node => node.id)).not.toContain('failed');
    expect(graph.nodes).toHaveLength(MAX_NODES);
    expect(graph.nodes[0].id).toBe('waiting');

    // Every node is live now: the oldest goes.
    spawn(graph, 'next3');
    expect(graph.nodes[0].id).not.toBe('waiting');
  });

  test('the step after the limit drops the oldest step', () => {
    const graph = createGraph();
    spawn(graph, 'a');
    for (let i = 0; i <= MAX_THINKING_STEPS; i += 1) {
      applyEvent(graph, 'AgentNodeThinking', { id: 'a', step: `s${i}` });
    }
    const steps = graph.nodes[0].thinkingSteps;
    expect(steps).toHaveLength(MAX_THINKING_STEPS);
    expect(steps[0]).toBe('s1');
  });
});

describe('layout', () => {
  test('children sit one column right of their parent, which is centred beside them', () => {
    const graph = createGraph();
    spawn(graph, 'root');
    spawn(graph, 'left', 'root');
    spawn(graph, 'right', 'root');
    const view = layout(graph, null);

    const root = position(view, 'root');
    const left = position(view, 'left');
    const right = position(view, 'right');
    expect(left.x).toBeGreaterThan(root.x);
    expect(left.x).toBe(right.x);
    expect(right.y).toBeGreaterThan(left.y);
    expect(root.y).toBe((left.y + right.y) / 2);
    expect(view.edges).toEqual([{ from: 'root', to: 'left' }, { from: 'root', to: 'right' }]);
  });

  test('a task filter hides other tasks, with or without the task- prefix', () => {
    const graph = createGraph();
    spawn(graph, 'a', null, TASK_A);
    spawn(graph, 'b', null, TASK_B);
    expect(layout(graph, TASK_B).nodes.map(p => p.node.id)).toEqual(['b']);
    expect(layout(graph, `task-${TASK_B}`).nodes.map(p => p.node.id)).toEqual(['b']);
    expect(layout(graph, null).nodes).toHaveLength(2);
  });

  test('a task view includes the children its nodes spawned in their own tasks', () => {
    const graph = createGraph();
    spawn(graph, 'coordinator', null, TASK_A);
    spawn(graph, 'child', 'coordinator', TASK_B);
    spawn(graph, 'grandchild', 'child', '33333333-3333-3333-3333-333333333333');
    spawn(graph, 'stranger', null, TASK_B);

    expect(layout(graph, TASK_A).nodes.map(p => p.node.id)).toEqual(['coordinator', 'child', 'grandchild']);
    // The child's own task shows its subtree, not its parent.
    expect(layout(graph, TASK_B).nodes.map(p => p.node.id)).toEqual(['child', 'grandchild', 'stranger']);
    expect(position(layout(graph, TASK_B), 'child').x).toBe(0);
  });

  test('a child whose parent was evicted becomes a root', () => {
    const graph = createGraph();
    spawn(graph, 'parent');
    spawn(graph, 'child', 'parent');
    for (let i = 0; i < MAX_NODES - 1; i += 1) spawn(graph, `filler${i}`);
    expect(graph.nodes.some(node => node.id === 'parent')).toBe(false);

    const view = layout(graph, null);
    expect(position(view, 'child').x).toBe(0);
    expect(view.edges).toEqual([]);
  });

  test('a parent cycle is still laid out once per node', () => {
    const graph = createGraph();
    spawn(graph, 'a', 'b');
    spawn(graph, 'b', 'a');
    const view = layout(graph, null);
    expect(view.nodes.map(p => p.node.id)).toEqual(['a', 'b']);
    expect(view.edges).toHaveLength(1);
  });

  test('an empty graph lays out nothing', () => {
    const view = layout(createGraph(), null);
    expect(view).toEqual({ nodes: [], edges: [] });
  });
});

describe('sessions', () => {
  const SESSION = '0193aaaa-0000-7000-8000-000000000001';
  const OTHER = '0193bbbb-0000-7000-8000-000000000002';
  const summary = (id, session, extra = {}) => ({
    id: `task-${id}`, description: `task ${id}`, kind: 'implement', state: 'Running',
    created_at: '2026-10-24T00:00:00Z', session, parent_id: null, ...extra,
  });
  const ROOT = `session:${SESSION}`;

  test('a session is titled by its first delegated task and active while a task runs', () => {
    const list = KoteliGraph.sessions([
      summary(TASK_B, SESSION, { description: 'later', created_at: '2026-10-24T00:00:09Z', state: 'Passed' }),
      summary(TASK_A, SESSION, { description: 'first', created_at: '2026-10-24T00:00:01Z', state: 'Passed' }),
      summary('child', SESSION, { description: 'child', created_at: '2026-10-24T00:00:00Z', parent_id: `task-${TASK_A}`, state: 'Queued' }),
      summary('loose', null),
    ]);
    expect(list).toHaveLength(1);
    expect(list[0]).toMatchObject({ id: ROOT, kind: 'session', title: 'first', active: true });
    expect(KoteliGraph.sessions([summary(TASK_A, SESSION, { state: 'Cancelled' })])[0].active).toBe(false);
  });

  const started = (graph, session, turn) =>
    applyEvent(graph, 'ChatTurnStarted', { session, turn_id: turn });
  const ended = (graph, session, turn, outcome) =>
    applyEvent(graph, 'ChatTurnEnded', { session, turn_id: turn, outcome });
  const stateOf = (graph, tasks, session) =>
    KoteliGraph.sessions(tasks, graph).find(root => root.session === session).state;

  test('a root follows its turns and open work, as SessionRoot::state does', () => {
    const graph = createGraph();
    expect(started(graph, SESSION, 't1')).toBe(true);
    expect(stateOf(graph, [], SESSION)).toBe('turn running');

    ended(graph, SESSION, 't1', 'failed');
    expect(stateOf(graph, [], SESSION)).toBe('turn failed');
    // Open delegated work outranks how the last turn ended.
    expect(stateOf(graph, [summary(TASK_A, SESSION)], SESSION)).toBe('working');
    expect(stateOf(graph, [summary(TASK_A, SESSION, { state: 'Passed' })], SESSION)).toBe('turn failed');

    started(graph, SESSION, 't2');
    ended(graph, SESSION, 't2', 'interrupted');
    expect(stateOf(graph, [], SESSION)).toBe('interrupted');
    started(graph, SESSION, 't3');
    ended(graph, SESSION, 't3', 'completed');
    expect(stateOf(graph, [], SESSION)).toBe('idle');
  });

  test('a root waiting for an approval says so until it is answered or ends, as SessionRoot::state does', () => {
    const graph = createGraph();
    const awaiting = (turn, tool) =>
      applyEvent(graph, 'ChatTurnAwaiting', tool === undefined
        ? { session: SESSION, turn_id: turn }
        : { session: SESSION, turn_id: turn, tool });
    const root = tasks => KoteliGraph.sessions(tasks, graph).find(entry => entry.session === SESSION);
    started(graph, SESSION, 't1');

    expect(awaiting('t1', 'write_file')).toBe(true);
    expect(awaiting('t1', 'write_file')).toBe(false);
    expect(root([])).toMatchObject({ state: 'waiting for approval', awaitingApproval: 'write_file' });
    // Open work does not outrank a human being asked.
    expect(root([summary(TASK_A, SESSION)]).state).toBe('waiting for approval');

    expect(awaiting('t1')).toBe(true);
    expect(stateOf(graph, [], SESSION)).toBe('turn running');

    awaiting('t1', 'bash');
    ended(graph, SESSION, 't1', 'interrupted');
    expect(root([]).awaitingApproval).toBe(null);

    // A wait of an older turn does not mark a newer one.
    started(graph, SESSION, 't2');
    expect(awaiting('t1', 'bash')).toBe(false);
    expect(stateOf(graph, [], SESSION)).toBe('turn running');
    expect(applyEvent(graph, 'ChatTurnAwaiting', { session: SESSION, turn_id: 't2', tool: 7 })).toBe(false);
  });

  test('an old turn\'s end leaves a newer turn running', () => {
    const graph = createGraph();
    started(graph, SESSION, 'new');
    ended(graph, SESSION, 'old', 'completed');
    expect(stateOf(graph, [], SESSION)).toBe('turn running');
  });

  test('a session is listed from its first turn, after those with tasks', () => {
    const graph = createGraph();
    started(graph, OTHER, 'turn');
    const list = KoteliGraph.sessions([summary(TASK_A, SESSION)], graph);
    expect(list.map(root => root.session)).toEqual([SESSION, OTHER]);
    expect(list[1]).toMatchObject({ id: `session:${OTHER}`, title: '', turnRunning: true, state: 'turn running' });
    // Without the graph, only the task list's sessions.
    expect(KoteliGraph.sessions([summary(TASK_A, SESSION)])).toHaveLength(1);
  });

  test('turn events are idempotent, malformed ones are ignored, and sessions are bounded', () => {
    const graph = createGraph();
    expect(started(graph, SESSION, 't')).toBe(true);
    expect(started(graph, SESSION, 't')).toBe(false);
    expect(ended(graph, SESSION, 't', 'cancelled')).toBe(false);
    expect(applyEvent(graph, 'ChatTurnStarted', { session: '', turn_id: 't' })).toBe(false);
    expect(applyEvent(graph, 'ChatTurnEnded', null)).toBe(false);
    expect(stateOf(graph, [], SESSION)).toBe('turn running');

    for (let i = 0; i < KoteliGraph.MAX_SESSION_TURNS + 3; i++) started(graph, `s${i}`, 't');
    expect(graph.turns).toHaveLength(KoteliGraph.MAX_SESSION_TURNS);
    // SESSION and s0..s2 were the oldest of MAX + 4 sessions.
    expect(graph.turns[0].session).toBe('s3');
  });

  test('a session graph hangs its delegated agents from the root, and their workers below', () => {
    const graph = createGraph();
    spawn(graph, 'coordinator', null, TASK_A);
    spawn(graph, 'worker', 'coordinator', 'child-task');
    spawn(graph, 'stranger', null, TASK_B);
    const tasks = [summary(TASK_A, SESSION), summary(TASK_B, OTHER)];
    const view = layout(graph, { session: SESSION }, tasks);
    expect(view.nodes.map(p => p.node.id)).toEqual([ROOT, 'coordinator', 'worker']);
    expect(view.edges).toEqual([{ from: ROOT, to: 'coordinator' }, { from: 'coordinator', to: 'worker' }]);
    expect(position(view, ROOT).x).toBe(0);
    expect(position(view, 'worker').x).toBeGreaterThan(position(view, 'coordinator').x);
  });

  test('a session with no agents yet still shows its root', () => {
    const view = layout(createGraph(), { session: SESSION }, []);
    expect(view.nodes.map(p => p.node.id)).toEqual([ROOT]);
  });

  test('the overview groups agents under one root per session; agents without one stand alone', () => {
    const graph = createGraph();
    spawn(graph, 'a', null, TASK_A);
    spawn(graph, 'b', null, TASK_B);
    spawn(graph, 'loose', null, 'no-session-task');
    const quiet = '0193cccc-0000-7000-8000-000000000003';
    const tasks = [summary(TASK_A, SESSION), summary(TASK_B, OTHER), summary('idle', quiet)];
    const view = layout(graph, null, tasks);
    const ids = view.nodes.map(p => p.node.id);
    expect(ids).toContain(ROOT);
    expect(ids).toContain(`session:${OTHER}`);
    expect(ids).not.toContain(`session:${quiet}`);
    expect(view.edges).toContainEqual({ from: ROOT, to: 'a' });
    expect(view.edges).toContainEqual({ from: `session:${OTHER}`, to: 'b' });
    expect(view.edges.some(edge => edge.to === 'loose')).toBe(false);
  });

  test('a task view draws no session root', () => {
    const graph = createGraph();
    spawn(graph, 'a', null, TASK_A);
    expect(layout(graph, TASK_A, [summary(TASK_A, SESSION)]).nodes.map(p => p.node.id)).toEqual(['a']);
  });

  test('a session root is never steerable', () => {
    const [root] = KoteliGraph.sessions([summary(TASK_A, SESSION)]);
    expect(KoteliGraph.steerActions(root).reason).toBe('not-steerable');
  });
});

describe('timeline', () => {
  test('keeps what an agent did in order, ending with its task', () => {
    const graph = createGraph();
    spawn(graph, 'a');
    applyEvent(graph, 'AgentNodeThinking', { id: 'a', step: 'plan' });
    applyEvent(graph, 'AgentNodeToolCall', { id: 'a', tool: 'read_file', args: '{}', result: 'ok' });
    applyEvent(graph, 'AgentNodeOutput', { id: 'a', summary: 'done it' });
    applyEvent(graph, 'TaskFailed', [TASK_A, {}]);
    expect(graph.nodes[0].timeline).toEqual([
      { kind: 'thinking', text: 'plan' },
      { kind: 'tool', tool: 'read_file', args: '{}', result: 'ok' },
      { kind: 'output', text: 'done it' },
      { kind: 'state', state: 'failed' },
    ]);
  });

  test('drops the oldest entry past its limit', () => {
    const graph = createGraph();
    spawn(graph, 'a');
    for (let i = 0; i <= KoteliGraph.MAX_TIMELINE; i += 1) {
      applyEvent(graph, 'AgentNodeThinking', { id: 'a', step: `s${i}` });
    }
    const timeline = graph.nodes[0].timeline;
    expect(timeline).toHaveLength(KoteliGraph.MAX_TIMELINE);
    expect(timeline[0].text).toBe('s1');
  });
});

describe('canvas geometry', () => {
  const { placeCards, wireEnds, wirePath, zoomAt, fitView, middleTruncate,
    CARD_WIDTH, CARD_HEADER, MIN_SCALE, MAX_SCALE } = KoteliGraph;

  test('a placed card keeps its place and a new card takes its layout position', () => {
    const graph = createGraph();
    spawn(graph, 'root');
    spawn(graph, 'moved', 'root');
    spawn(graph, 'fresh', 'root');
    const view = layout(graph, null);
    const positions = placeCards(view, { moved: { x: 900, y: -40 }, gone: { x: 1, y: 1 } });
    expect(positions.get('moved')).toEqual({ x: 900, y: -40 });
    expect(positions.get('fresh')).toEqual({ x: position(view, 'fresh').x, y: position(view, 'fresh').y });
    expect(positions.has('gone')).toBe(false);
  });

  test('a saved position that is not a number is ignored', () => {
    const graph = createGraph();
    spawn(graph, 'a');
    const positions = placeCards(layout(graph, null), { a: { x: 'left', y: 3 } });
    expect(positions.get('a')).toEqual({ x: 0, y: 0 });
  });

  test('a wire runs from the parent right edge to the child left edge and follows moves', () => {
    const ends = wireEnds({ x: 0, y: 0 }, { x: 400, y: 200 }, false, false);
    expect(ends.from.x).toBe(CARD_WIDTH);
    expect(ends.to.x).toBe(400);
    expect(ends.from.y).toBe(ends.to.y - 200);
    const collapsed = wireEnds({ x: 0, y: 0 }, { x: 400, y: 200 }, true, true);
    expect(collapsed.from.y).toBe(CARD_HEADER / 2);

    const { d, mid } = wirePath(ends.from, ends.to);
    expect(d.startsWith(`M${ends.from.x},${ends.from.y} C`)).toBe(true);
    expect(d.endsWith(`${ends.to.x},${ends.to.y}`)).toBe(true);
    expect(mid.x).toBeCloseTo((ends.from.x + ends.to.x) / 2);
    expect(mid.y).toBeCloseTo((ends.from.y + ends.to.y) / 2);
  });

  test('zoom keeps the point under the cursor and stays within its bounds', () => {
    const view = { x: 10, y: 20, scale: 1 };
    const zoomed = zoomAt(view, 1.5, 110, 220);
    expect(zoomed.scale).toBe(1.5);
    expect((110 - zoomed.x) / zoomed.scale).toBeCloseTo((110 - view.x) / view.scale);
    expect((220 - zoomed.y) / zoomed.scale).toBeCloseTo((220 - view.y) / view.scale);
    expect(zoomAt(view, 100, 0, 0).scale).toBe(MAX_SCALE);
    expect(zoomAt(view, 0.001, 0, 0).scale).toBe(MIN_SCALE);
  });

  test('fit shows every card without enlarging past 1:1', () => {
    const positions = new Map([['a', { x: 0, y: 0 }], ['b', { x: 2000, y: 1000 }]]);
    const fitted = fitView(positions, 800, 600);
    expect(fitted.scale).toBeLessThan(1);
    const right = 2000 * fitted.scale + fitted.x + CARD_WIDTH * fitted.scale;
    expect(fitted.x).toBeGreaterThanOrEqual(0);
    expect(right).toBeLessThanOrEqual(800);

    expect(fitView(new Map([['a', { x: 0, y: 0 }]]), 4000, 4000).scale).toBe(1);
    expect(fitView(new Map(), 800, 600)).toEqual({ x: 32, y: 32, scale: 1 });
  });

  test('middle truncation keeps both ends', () => {
    expect(middleTruncate('short', 10)).toBe('short');
    const cut = middleTruncate('touch both files — src/lib.rs', 22);
    expect(cut).toHaveLength(22);
    expect(cut.startsWith('touch both')).toBe(true);
    expect(cut.endsWith('src/lib.rs')).toBe(true);
  });
});

describe('task list', () => {
  const task = (id, parent_id, session) => ({ id, parent_id, session, description: id });

  test('children follow their parent with a depth; an orphan is a root', () => {
    const tree = KoteliGraph.taskTree([
      task('a'), task('b'), task('a1', 'a'), task('a1x', 'a1'), task('orphan', 'gone'), task('a2', 'a'),
    ]).map(({ depth, task }) => `${depth}:${task.id}`);
    expect(tree).toEqual(['0:a', '1:a1', '2:a1x', '1:a2', '0:b', '0:orphan']);
  });

  test('a parent cycle keeps each task once', () => {
    expect(KoteliGraph.taskTree([task('p', 'q'), task('q', 'p')])).toHaveLength(2);
  });

  test('the session label is the first eight characters', () => {
    expect(KoteliGraph.sessionLabel(task('a', null, '0123456789abcdef'))).toBe('01234567');
    expect(KoteliGraph.sessionLabel(task('a'))).toBe('');
  });
});

describe('steering', () => {
  const { steerActions } = KoteliGraph;

  function worker() {
    const graph = createGraph();
    spawn(graph, 'w');
    applyEvent(graph, 'AgentNodeMessage', { id: 'w', role: 'task', content: 'edit src/lib.rs' });
    return graph;
  }

  test('a worker is steerable once it publishes its task, a coordinator never', () => {
    const graph = worker();
    spawn(graph, 'coordinator');
    expect(graph.nodes[0].steerable).toBe(true);
    expect(steerActions(graph.nodes[0]).actions).toEqual(['ask', 'interrupt', 'take_control']);
    expect(steerActions(graph.nodes[1])).toMatchObject({ actions: [], reason: 'not-steerable' });
  });

  test('a finished worker offers nothing', () => {
    const graph = worker();
    applyEvent(graph, 'TaskCompleted', [TASK_A, { Ok: null }]);
    expect(steerActions(graph.nodes[0])).toMatchObject({ actions: [], reason: 'finished' });
  });

  test('controls follow the steering mode', () => {
    const graph = worker();
    const node = graph.nodes[0];
    applyEvent(graph, 'AgentNodeControl', { id: 'w', mode: 'paused' });
    expect(node.control).toBe('paused');
    expect(steerActions(node).actions).toEqual(['ask', 'take_control', 'release']);
    applyEvent(graph, 'AgentNodeControl', { id: 'w', mode: 'awaiting' });
    expect(steerActions(node).actions).toEqual(['ask', 'release']);
    expect(applyEvent(graph, 'AgentNodeControl', { id: 'w', mode: 'asleep' })).toBe(false);
  });

  test('an approval is pending until decided, then updated in place', () => {
    const graph = worker();
    const node = graph.nodes[0];
    applyEvent(graph, 'AgentNodeApproval', { id: 'w', call_id: 'c1', tool: 'write_file', args: '{}', state: 'pending' });
    expect(steerActions(node).pending.map(entry => entry.callId)).toEqual(['c1']);
    applyEvent(graph, 'AgentNodeApproval', { id: 'w', call_id: 'c1', tool: 'write_file', args: '{}', state: 'denied' });
    expect(steerActions(node).pending).toEqual([]);
    const approvals = node.timeline.filter(entry => entry.kind === 'approval');
    expect(approvals).toEqual([{ kind: 'approval', callId: 'c1', tool: 'write_file', args: '{}', state: 'denied' }]);
  });

  test('a step that repeats the answer just before it is not shown twice', () => {
    const graph = worker();
    applyEvent(graph, 'AgentNodeMessage', { id: 'w', role: 'assistant', content: 'done it' });
    applyEvent(graph, 'AgentNodeThinking', { id: 'w', step: 'done it' });
    applyEvent(graph, 'AgentNodeThinking', { id: 'w', step: 'a real thought' });
    const kinds = graph.nodes[0].timeline.map(entry => entry.kind + ':' + (entry.text || ''));
    expect(kinds).toEqual(['message:edit src/lib.rs', 'message:done it', 'thinking:a real thought']);
    expect(graph.nodes[0].thinkingSteps).toEqual(['done it', 'a real thought']);
  });

  test('the pane merges the task prompt and keeps only meaningful mode changes', () => {
    const graph = worker();
    for (const [name, payload] of [
      ['AgentNodeMessage', { role: 'task', content: 'file: src/lib.rs' }],
      ['AgentNodeControl', { mode: 'controlled' }],
      ['AgentNodeControl', { mode: 'awaiting' }],
      ['AgentNodeControl', { mode: 'controlled' }],
      ['AgentNodeControl', { mode: 'interrupting' }],
      ['AgentNodeControl', { mode: 'running' }],
    ]) {
      applyEvent(graph, name, { id: 'w', ...payload });
    }
    const shown = KoteliGraph.paneEntries(graph.nodes[0].timeline);
    expect(shown[0]).toMatchObject({ kind: 'message', role: 'task', parts: 2, text: 'edit src/lib.rs\n\nfile: src/lib.rs' });
    expect(shown.slice(1).map(entry => entry.mode)).toEqual(['controlled', 'interrupting', 'running']);
    // The model keeps everything.
    expect(graph.nodes[0].timeline).toHaveLength(7);
  });

  test('taking control while paused still reads as taking control', () => {
    const graph = worker();
    for (const mode of ['interrupting', 'paused', 'awaiting', 'controlled']) {
      applyEvent(graph, 'AgentNodeControl', { id: 'w', mode });
    }
    const modes = KoteliGraph.paneEntries(graph.nodes[0].timeline)
      .filter(entry => entry.kind === 'control')
      .map(entry => entry.mode);
    expect(modes).toEqual(['interrupting', 'paused', 'controlled']);
  });

  test('ignores malformed steering events', () => {
    const graph = worker();
    expect(applyEvent(graph, 'AgentNodeMessage', { id: 'w', role: 'robot', content: 'x' })).toBe(false);
    expect(applyEvent(graph, 'AgentNodeMessage', { id: 'w', role: 'human' })).toBe(false);
    expect(applyEvent(graph, 'AgentNodeApproval', { id: 'w', call_id: 'c', state: 'maybe' })).toBe(false);
  });
});

describe('agent metrics', () => {
  const { formatTokens, formatDuration, metricsSummary, metricsDetail } = KoteliGraph;
  const call = (agentId, total, status = 'exact') => ({
    agent_id: agentId, task_id: TASK_A, telemetry: { manifest: {}, usage: { status, total_tokens: total } },
  });
  const run = (agentId, tokens, latency) => ({
    agent_id: agentId, task_id: TASK_A, token_usage: tokens, latency_ms: latency, model: 'gpt-x',
  });

  test('model calls add up and a run reported twice counts once', () => {
    const graph = createGraph();
    spawn(graph, 'w');
    expect(applyEvent(graph, 'LLMCallCompleted', call('w', 1000))).toBe(true);
    expect(metricsSummary(graph.nodes[0])).toBe('1k tok');

    applyEvent(graph, 'LLMCallCompleted', call('w', 250));
    // An older daemon reports the finished run twice.
    applyEvent(graph, 'AIThinkCompleted', run('w', 1250, 4120));
    applyEvent(graph, 'AIThinkCompleted', run('w', 1250, 4120));

    const node = graph.nodes[0];
    expect(node.metrics.modelCalls).toBe(2);
    expect(node.metrics.tokens).toBe(1250);
    expect(metricsSummary(node)).toBe('1.2k tok · 4.1s');
    expect(metricsDetail(node)).toBe('2 model calls · 1.2k tokens · gpt-x · 4.1s');
  });

  test('estimated usage is marked and a run total fills in missing calls', () => {
    const graph = createGraph();
    spawn(graph, 'e');
    spawn(graph, 'u');
    applyEvent(graph, 'LLMCallCompleted', {
      agent_id: 'e', task_id: TASK_A, telemetry: { usage: { status: 'estimated', input_tokens: 800, output_tokens: 30 } },
    });
    applyEvent(graph, 'AIThinkCompleted', run('u', 2400, 850));

    expect(metricsSummary(graph.nodes[0])).toBe('~830 tok');
    expect(metricsDetail(graph.nodes[0])).toBe('1 model call · ~830 tokens');
    expect(metricsSummary(graph.nodes[1])).toBe('2.4k tok · 850ms');
  });

  test('an agent without model calls has no metrics line, and unknown agents are ignored', () => {
    const graph = createGraph();
    spawn(graph, 'c');
    applyEvent(graph, 'AIThinkCompleted', run('c', 0, 3000));
    expect(applyEvent(graph, 'LLMCallCompleted', call('nobody', 40))).toBe(false);
    expect(applyEvent(graph, 'AIThinkCompleted', {})).toBe(false);

    expect(metricsSummary(graph.nodes[0])).toBe(null);
    expect(metricsDetail(graph.nodes[0])).toBe(null);
    expect(graph.nodes.length).toBe(1);
  });

  test('token counts and run times stay short, as the Rust clients print them', () => {
    expect([0, 830, 1000, 1250, 9990, 45600, 1250000, 12000000].map(formatTokens))
      .toEqual(['0', '830', '1k', '1.2k', '9.9k', '45k', '1.2M', '12M']);
    expect([850, 4120, 59999, 125000].map(formatDuration)).toEqual(['850ms', '4.1s', '59.9s', '2m 05s']);
  });
});

describe("the daemon's graph", () => {
  const { loadSnapshot, applyEventAt, loadDetail, latestLine, stepCount, toolCount, steerActions } = KoteliGraph;
  const WORKER = 'w';
  const card = {
    id: `agent-${WORKER}`, label: 'implement', title: 'edit src/lib.rs', parent_id: 'agent-c',
    task_id: `task-${TASK_A}`, session: 's1', state: 'tool_calling', control: 'awaiting',
    steerable: true, latest_line: 'reading', pending_approval: 'c1', steps: 2, tool_calls: 1,
    metrics: { model_calls: 2, tokens: 1200, estimated: false, model: 'fake', run_ms: 600 },
  };
  const snapshot = {
    next_cursor: 10, complete: true,
    sessions: [{ session: 's1', title: 'fix', tasks: 1, open_tasks: 1, running_turn: 't1', awaiting_approval: 'write_file' }],
    nodes: [card],
  };
  const thought = step => ({ id: WORKER, task_id: TASK_A, step });

  // Cards name an agent as AgentId displays it (`agent-<uuid>`); events
  // carry the bare uuid it serializes to.
  test('live events reach an agent from the snapshot by its bare id', () => {
    const UUID = '0193cccc-0000-7000-8000-000000000003';
    const PARENT = '0193dddd-0000-7000-8000-000000000004';
    const graph = createGraph();
    loadSnapshot(graph, { ...snapshot, nodes: [{ ...card, id: `agent-${UUID}`, parent_id: `agent-${PARENT}` }] });
    expect(graph.nodes[0].id).toBe(UUID);
    expect(graph.nodes[0].parentId).toBe(PARENT);

    expect(applyEventAt(graph, 'AgentNodeControl', { id: UUID, task_id: TASK_A, mode: 'running' }, 11)).toBe(true);
    expect(graph.nodes[0].control).toBe('running');
    spawn(graph, 'child', UUID);
    expect(layout(graph, TASK_A).edges).toEqual([{ from: UUID, to: 'child' }]);

    const detail = { next_cursor: 12, card: { ...card, id: `agent-${UUID}`, control: 'paused' }, timeline: [] };
    expect(loadDetail(graph, detail)).toBe(true);
    expect(graph.nodes[0].control).toBe('paused');
  });

  test('a snapshot seeds the cards and turns', () => {
    const graph = createGraph();
    spawn(graph, 'stale');
    loadSnapshot(graph, snapshot);
    expect(graph.nodes.map(node => node.id)).toEqual([WORKER]);
    const node = graph.nodes[0];
    expect(node.partial).toBe(true);
    expect(node.state).toBe('tool');
    expect(node.taskId).toBe(TASK_A);
    expect(latestLine(node)).toBe('reading');
    expect([stepCount(node), toolCount(node)]).toEqual([2, 1]);
    expect(node.metrics).toEqual({ modelCalls: 2, tokens: 1200, estimated: false, model: 'fake', runMs: 600 });
    expect(steerActions(node).pending.map(entry => entry.callId)).toEqual(['c1']);
    expect(graph.turns).toEqual([{ session: 's1', running: 't1', last: null, awaiting: 'write_file' }]);
    // An answered approval no longer waits.
    applyEventAt(graph, 'AgentNodeApproval', { id: WORKER, call_id: 'c1', tool: 'bash', args: 'ls', state: 'approved' }, 10);
    expect(steerActions(node).pending).toEqual([]);
  });

  test('a detail fills in the history; events it holds are skipped and later ones applied', () => {
    const graph = createGraph();
    loadSnapshot(graph, snapshot);
    spawn(graph, 'agent-other');
    const detail = {
      next_cursor: 12,
      card: { ...card, latest_line: 'editing', steps: 2 },
      timeline: [
        { kind: 'message', role: 'task', text: 'edit src/lib.rs' },
        { kind: 'thinking', text: 'reading' },
        { kind: 'thinking', text: 'editing' },
        { kind: 'tool', tool: 'read_file', args: '{}', result: 'ok' },
        { kind: 'approval', call_id: 'c1', tool: 'bash', args: 'ls', state: 'pending' },
      ],
    };
    // Seen while the detail was on its way: 11 is in it, 12 is not.
    const later = [
      { cursor: 11, name: 'AgentNodeThinking', payload: thought('editing') },
      { cursor: 12, name: 'AgentNodeThinking', payload: thought('testing') },
      { cursor: 12, name: 'AgentNodeThinking', payload: { id: 'agent-other', task_id: TASK_A, step: 'x' } },
    ];

    expect(loadDetail(graph, detail, later)).toBe(true);

    const node = graph.nodes.find(n => n.id === WORKER);
    expect(node.partial).toBe(false);
    expect(node.thinkingSteps).toEqual(['reading', 'editing', 'testing']);
    expect(node.timeline.map(entry => entry.kind))
      .toEqual(['message', 'thinking', 'thinking', 'tool', 'approval', 'thinking']);
    expect(stepCount(node)).toBe(3);
    expect(graph.nodes.find(n => n.id === 'agent-other').thinkingSteps).toEqual([]);
    // The same event again over SSE is skipped; a task end after it settles.
    expect(applyEventAt(graph, 'AgentNodeThinking', thought('editing'), 11)).toBe(false);
    applyEventAt(graph, 'TaskCompleted', [`task-${TASK_A}`, { Ok: null }], 13);
    expect(node.state).toBe('done');
    expect(loadDetail(graph, { ...detail, card: { ...card, id: 'agent-gone' } })).toBe(false);
  });

  test('a timeline keeps its text within the budget and its task prompt', () => {
    const graph = createGraph();
    spawn(graph, 'w');
    applyEvent(graph, 'AgentNodeMessage', { id: 'w', role: 'task', content: 'task: tidy' });
    const result = 'x'.repeat(16 * 1024);
    for (let i = 0; i < 40; i++) applyEvent(graph, 'AgentNodeToolCall', { id: 'w', tool: 'read_file', args: '{}', result });
    const node = graph.nodes[0];
    expect(node.timelineBytes).toBeLessThanOrEqual(KoteliGraph.MAX_TIMELINE_BYTES);
    expect(node.timeline.length).toBeLessThan(41);
    expect(node.timeline[0]).toEqual({ kind: 'message', role: 'task', text: 'task: tidy' });
  });
});

describe('accessibility', () => {
  const SESSION = '0193aaaa-0000-7000-8000-000000000001';
  const OTHER = '0193bbbb-0000-7000-8000-000000000002';
  const TASK_B = '22222222-2222-2222-2222-222222222222';
  const task = (id, session) => ({
    id: `task-${id}`, description: `task ${id}`, kind: 'implement', state: 'Running',
    created_at: '2026-10-24T00:00:00Z', session, parent_id: null,
  });

  test('tree order walks each root and then its subtrees, not arrival order', () => {
    const graph = createGraph();
    spawn(graph, 'coordinator');
    spawn(graph, 'w1', 'coordinator');
    spawn(graph, 'other', null, TASK_B);
    spawn(graph, 'w2', 'coordinator');
    const tasks = [task(TASK_A, SESSION), task(TASK_B, OTHER)];
    const view = layout(graph, null, tasks);
    expect(view.nodes.map(p => p.node.id)).toEqual(
      [`session:${SESSION}`, `session:${OTHER}`, 'coordinator', 'w1', 'other', 'w2']);
    expect(KoteliGraph.treeOrder(view)).toEqual(
      [`session:${SESSION}`, 'coordinator', 'w1', 'w2', `session:${OTHER}`, 'other']);
  });

  test('tree order keeps every card once, cycles included', () => {
    const view = {
      nodes: ['a', 'b', 'c'].map(id => ({ node: { id } })),
      edges: [{ from: 'a', to: 'b' }, { from: 'b', to: 'a' }, { from: 'c', to: 'gone' }],
    };
    expect(KoteliGraph.treeOrder(view)).toEqual(['c', 'a', 'b']);
  });

  test('a wait for a human is reported once, and again after it ends', () => {
    const graph = createGraph();
    spawn(graph, 'w');
    const waiting = new Set();
    expect(KoteliGraph.newWaits(graph, waiting)).toEqual([]);
    applyEvent(graph, 'AgentNodeControl', { id: 'w', mode: 'awaiting' });
    expect(KoteliGraph.newWaits(graph, waiting).map(node => node.id)).toEqual(['w']);
    applyEvent(graph, 'AgentNodeControl', { id: 'w', mode: 'paused' });
    expect(KoteliGraph.newWaits(graph, waiting)).toEqual([]);
    applyEvent(graph, 'AgentNodeControl', { id: 'w', mode: 'running' });
    expect(KoteliGraph.newWaits(graph, waiting)).toEqual([]);
    applyEvent(graph, 'AgentNodeControl', { id: 'w', mode: 'awaiting' });
    expect(KoteliGraph.newWaits(graph, waiting).map(node => node.id)).toEqual(['w']);
    applyEvent(graph, 'TaskFailed', [TASK_A, 'broke']);
    expect(KoteliGraph.newWaits(graph, waiting)).toEqual([]);
    expect(waiting.size).toBe(0);
  });
});

describe('the lifecycle', () => {
  const { applyEventAt, loadSnapshot, loadDetail, waitsForSubAgents } = KoteliGraph;
  const moved = (id, to) => ({ id, task_id: TASK_A, from: 'running', to });

  test('a parent waiting on its sub-agents says so until it runs or settles', () => {
    const graph = createGraph();
    spawn(graph, 'p');
    const parent = graph.nodes[0];
    expect(waitsForSubAgents(parent)).toBe(false);

    expect(applyEvent(graph, 'AgentLifecycleChanged', moved('p', 'waiting'))).toBe(true);
    expect(waitsForSubAgents(parent)).toBe(true);
    expect(applyEvent(graph, 'AgentLifecycleChanged', moved('p', 'waiting'))).toBe(false);
    expect(applyEvent(graph, 'AgentLifecycleChanged', moved('p', 'sleeping'))).toBe(false);

    applyEvent(graph, 'AgentLifecycleChanged', moved('p', 'running'));
    expect(waitsForSubAgents(parent)).toBe(false);
    applyEvent(graph, 'AgentLifecycleChanged', moved('p', 'waiting'));
    applyEvent(graph, 'TaskCompleted', [TASK_A, { Ok: null }]);
    expect(parent.state).toBe('done');
    expect(waitsForSubAgents(parent)).toBe(false);
  });

  test('a card carries it, and an event the card already holds is skipped', () => {
    const graph = createGraph();
    const card = {
      id: 'agent-p', label: 'coordinate', title: 'split', task_id: `task-${TASK_A}`, state: 'thinking',
      lifecycle: 'waiting', control: 'running', steerable: false, steps: 0, tool_calls: 0,
      metrics: { model_calls: 0, tokens: 0, estimated: false },
    };
    loadSnapshot(graph, { next_cursor: 10, complete: true, sessions: [], nodes: [card] });
    expect(waitsForSubAgents(graph.nodes[0])).toBe(true);

    expect(applyEventAt(graph, 'AgentLifecycleChanged', moved('p', 'running'), 9)).toBe(false);
    expect(graph.nodes[0].lifecycle).toBe('waiting');
    expect(applyEventAt(graph, 'AgentLifecycleChanged', moved('p', 'running'), 11)).toBe(true);
    expect(waitsForSubAgents(graph.nodes[0])).toBe(false);

    expect(loadDetail(graph, { next_cursor: 12, card: { ...card, lifecycle: 'waiting' }, timeline: [] })).toBe(true);
    expect(graph.nodes[0].lifecycle).toBe('waiting');
    loadSnapshot(graph, { next_cursor: 13, complete: true, sessions: [], nodes: [{ ...card, lifecycle: undefined }] });
    expect(graph.nodes[0].lifecycle).toBe(null);
  });
});
