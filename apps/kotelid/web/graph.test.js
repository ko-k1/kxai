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
  test('children sit one row below their parent, which is centred over them', () => {
    const graph = createGraph();
    spawn(graph, 'root');
    spawn(graph, 'left', 'root');
    spawn(graph, 'right', 'root');
    const view = layout(graph, null);

    const root = position(view, 'root');
    const left = position(view, 'left');
    const right = position(view, 'right');
    expect(left.y).toBeGreaterThan(root.y);
    expect(left.y).toBe(right.y);
    expect(right.x).toBeGreaterThan(left.x);
    expect(root.x).toBe((left.x + right.x) / 2);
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
    expect(position(layout(graph, TASK_B), 'child').y).toBe(0);
  });

  test('a child whose parent was evicted becomes a root', () => {
    const graph = createGraph();
    spawn(graph, 'parent');
    spawn(graph, 'child', 'parent');
    for (let i = 0; i < MAX_NODES - 1; i += 1) spawn(graph, `filler${i}`);
    expect(graph.nodes.some(node => node.id === 'parent')).toBe(false);

    const view = layout(graph, null);
    expect(position(view, 'child').y).toBe(0);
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

  test('an empty graph has no size', () => {
    const view = layout(createGraph(), null);
    expect(view).toMatchObject({ nodes: [], edges: [], width: 0, height: 0 });
  });
});
