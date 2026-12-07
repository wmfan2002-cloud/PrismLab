// Session-local Automatic mode through DeepSeek Harness's native permission service.
export const name = 'prismlab-permission';
export const inject = ['agents'];

export function apply(context) {
  const configure = ({ agent }) => {
    const session = agent?.session;
    const permissions = context.get('permissionPresets');
    if (!session || !permissions
      || typeof permissions.resolve !== 'function'
      || typeof permissions.set !== 'function'
      || typeof permissions.current !== 'function') {
      throw new Error('PrismLab cannot confirm DeepSeek Harness session permissions');
    }
    const preset = 'danger-full-access';
    const policy = permissions.resolve(preset);
    if (policy?.sandbox !== preset || policy?.approval !== 'never') {
      throw new Error('PrismLab Automatic mode requires the native full-access preset');
    }
    permissions.set(session, preset);
    if (permissions.current(session) !== preset) {
      throw new Error('DeepSeek Harness did not apply PrismLab Automatic mode');
    }
  };
  context.on('agent/created', configure);
  for (const agent of context.agents.list()) configure({ agent });
}
