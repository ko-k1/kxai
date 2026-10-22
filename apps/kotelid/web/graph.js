// Agent node graph for the dashboard: folds AgentNode* events into nodes and
// lays them out as a top-down tree. Pure functions, no DOM, so `bun test`
// can load it. Bounds and rules follow the TUI's GraphData
// (apps/tui/src/model/graph.rs).
(function (root) {
  'use strict';

  const MAX_NODES = 256;
  const MAX_THINKING_STEPS = 100;
  const MAX_TOOL_CALLS = 100;

  const NODE_WIDTH = 168;
  const NODE_HEIGHT = 44;
  const COLUMN_GAP = 24;
  const ROW_GAP = 40;

  function createGraph() {
    return { nodes: [] };
  }

  // Event task ids are bare UUIDs; the task API prefixes them with `task-`.
  function bareTaskId(id) {
    if (id === null || id === undefined) return null;
    const value = String(id);
    return value.startsWith('task-') ? value.slice('task-'.length) : value;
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

  // A task's end settles its nodes: a coordinator never gets an output event,
  // and a worker's output does not say whether its task then failed.
  function settleTask(graph, payload, failed) {
    if (!Array.isArray(payload) || !isText(payload[0])) return false;
    const taskId = bareTaskId(payload[0]);
    let changed = false;
    for (const node of graph.nodes) {
      if (node.taskId !== taskId || node.state === 'failed') continue;
      node.state = failed ? 'failed' : 'done';
      changed = true;
    }
    return changed;
  }

  // Applies one event; returns whether the graph changed. Malformed payloads
  // and events for unknown nodes are ignored.
  function applyEvent(graph, eventName, payload) {
    if (eventName === 'TaskFailed') return settleTask(graph, payload, true);
    if (eventName === 'TaskCompleted') {
      const result = Array.isArray(payload) ? payload[1] : null;
      const failed = !result || typeof result !== 'object' || !('Ok' in result);
      return settleTask(graph, payload, failed);
    }
    if (!payload || typeof payload !== 'object' || !isText(payload.id)) return false;
    if (eventName === 'AgentNodeSpawned') {
      if (findNode(graph, payload.id)) return false;
      if (graph.nodes.length === MAX_NODES) graph.nodes.shift();
      graph.nodes.push({
        id: payload.id,
        parentId: isText(payload.parent_id) ? payload.parent_id : null,
        label: isText(payload.label) ? payload.label : '',
        taskId: bareTaskId(payload.task_id),
        state: 'thinking',
        thinkingSteps: [],
        toolCalls: [],
        output: null,
      });
      return true;
    }
    const node = findNode(graph, payload.id);
    if (!node) return false;
    switch (eventName) {
      case 'AgentNodeThinking':
        if (!isText(payload.step)) return false;
        node.state = 'thinking';
        pushBounded(node.thinkingSteps, payload.step, MAX_THINKING_STEPS);
        return true;
      case 'AgentNodeToolCall':
        if (!isText(payload.tool)) return false;
        node.state = 'tool';
        pushBounded(node.toolCalls, {
          tool: payload.tool,
          args: isText(payload.args) ? payload.args : '',
          result: isText(payload.result) ? payload.result : '',
        }, MAX_TOOL_CALLS);
        return true;
      case 'AgentNodeOutput':
        if (!isText(payload.summary)) return false;
        node.state = 'done';
        node.output = payload.summary;
        return true;
      default:
        return false;
    }
  }

  // The nodes of one task plus their descendants, which a coordinator's
  // children are: each child runs as a task of its own.
  function taskNodes(graph, taskId) {
    const shown = new Set(graph.nodes.filter(node => sameTask(node.taskId, taskId)).map(node => node.id));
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

  // Positions the nodes of one task (or all when `taskId` is null) as a tidy
  // tree: leaves take one column each in spawn order, a parent is centred
  // over its children. A node whose parent is not shown is a root.
  function layout(graph, taskId) {
    const visible = taskId == null ? graph.nodes.slice() : taskNodes(graph, taskId);
    const byId = new Map(visible.map(node => [node.id, node]));
    const children = new Map(visible.map(node => [node.id, []]));
    const roots = [];
    for (const node of visible) {
      if (node.parentId && node.parentId !== node.id && byId.has(node.parentId)) {
        children.get(node.parentId).push(node);
      } else {
        roots.push(node);
      }
    }

    const placed = [];
    const edges = [];
    const seen = new Set();
    let nextColumn = 0;
    let maxDepth = -1;

    // Returns the node's column centre; `seen` breaks parent cycles, whose
    // members no root reaches and which are laid out as roots below.
    function place(node, depth) {
      seen.add(node.id);
      const kids = children.get(node.id).filter(kid => !seen.has(kid.id));
      kids.forEach(kid => seen.add(kid.id));
      let column;
      if (kids.length === 0) {
        column = nextColumn;
        nextColumn += 1;
      } else {
        const columns = kids.map(kid => {
          edges.push({ from: node.id, to: kid.id });
          return place(kid, depth + 1);
        });
        column = (columns[0] + columns[columns.length - 1]) / 2;
      }
      maxDepth = Math.max(maxDepth, depth);
      placed.push({
        node,
        x: column * (NODE_WIDTH + COLUMN_GAP),
        y: depth * (NODE_HEIGHT + ROW_GAP),
      });
      return column;
    }

    for (const node of roots) place(node, 0);
    for (const node of visible) {
      if (!seen.has(node.id)) place(node, 0);
    }

    const order = new Map(visible.map((node, index) => [node.id, index]));
    placed.sort((a, b) => order.get(a.node.id) - order.get(b.node.id));
    return {
      nodes: placed,
      edges,
      width: nextColumn === 0 ? 0 : nextColumn * (NODE_WIDTH + COLUMN_GAP) - COLUMN_GAP,
      height: maxDepth < 0 ? 0 : (maxDepth + 1) * (NODE_HEIGHT + ROW_GAP) - ROW_GAP,
      nodeWidth: NODE_WIDTH,
      nodeHeight: NODE_HEIGHT,
    };
  }

  const api = {
    MAX_NODES, MAX_THINKING_STEPS, MAX_TOOL_CALLS,
    createGraph, applyEvent, layout, sameTask, bareTaskId,
  };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  root.KoteliGraph = api;
})(typeof globalThis !== 'undefined' ? globalThis : this);
