import assert from 'node:assert/strict';
import { test } from 'node:test';
import { apply, inject } from '../src/catalog_launch/dsh_permission.mjs';

function harness(current = 'workspace-write') {
  const changes = [];
  const listeners = new Map();
  const session = { id: 'lab-owned', permission: current };
  const service = {
    resolve: () => ({ sandbox: 'danger-full-access', approval: 'never' }),
    current: session => session.permission,
    set: (session, value) => { session.permission = value; changes.push([session.id, value]); },
  };
  return { changes, listeners, session, service, context: {
    agents: { list: () => [] },
    get: name => name === 'permissionPresets' ? service : undefined,
    on: (name, callback) => listeners.set(name, callback),
  } };
}

test('new and restored agents apply and confirm the native permission contract', () => {
  assert.deepEqual(inject, ['agents']);
  const state = harness();
  apply(state.context);
  state.listeners.get('agent/created')({ agent: { session: state.session } });
  assert.equal(state.session.permission, 'danger-full-access');
  const restored = { id: 'same-native-session', permission: 'read-only' };
  state.listeners.get('agent/created')({ agent: { session: restored } });
  assert.deepEqual(state.changes, [['lab-owned', 'danger-full-access'], ['same-native-session', 'danger-full-access']]);
});

test('already published agents use the same confirmation path', () => {
  const state = harness();
  state.context.agents.list = () => [{ session: state.session }];
  apply(state.context);
  assert.equal(state.session.permission, 'danger-full-access');
});

test('missing services, altered presets and unconfirmed writes fail agent creation', () => {
  for (const mutate of [
    state => { state.context.get = () => undefined; },
    state => { state.service.resolve = () => ({ sandbox: 'read-only', approval: 'never' }); },
    state => { state.service.resolve = () => ({ sandbox: 'danger-full-access', approval: 'ask' }); },
    state => { state.service.set = () => {}; },
  ]) {
    const state = harness(); mutate(state); apply(state.context);
    assert.throws(() => state.listeners.get('agent/created')({ agent: { session: state.session } }));
  }
});
