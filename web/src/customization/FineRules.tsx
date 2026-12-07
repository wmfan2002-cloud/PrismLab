import { useId } from 'react';
import type { FineToolRules, GranularApprovalDomains, Run } from '../api';
import type { FineRuleField } from './fineRuleFields';

export function defaultFineRules(): FineToolRules { return { mode: 'task_approved', edit_roots: ['.'], test_commands: [] }; }

export function allAskDomains(): GranularApprovalDomains {
  return {
    sandbox: 'ask',
    rules: 'ask',
    skill: 'ask',
    request_permissions: 'ask',
    mcp_elicitations: 'ask',
  };
}

export function defaultFineDomains(rules: FineToolRules): GranularApprovalDomains {
  if (rules.mode === 'all_ask') return allAskDomains();
  return {
    sandbox: 'allow_in_scope',
    rules: 'allow_in_scope',
    skill: 'ask',
    request_permissions: 'ask',
    mcp_elicitations: 'ask',
  };
}

function isAllAskDomains(domains: GranularApprovalDomains): boolean {
  return domains.sandbox === 'ask'
    && domains.rules === 'ask'
    && domains.skill === 'ask'
    && domains.request_permissions === 'ask'
    && domains.mcp_elicitations === 'ask';
}

export function FineRulesEditor({ value, onChange, issue }: { value: FineToolRules; onChange: (value: FineToolRules) => void; issue?: { field: string; message: string } | null }) {
  const id = useId();
  const field = (name: FineRuleField) => ({ 'data-task-field': name, 'aria-invalid': issue?.field === name || undefined, 'aria-describedby': issue?.field === name ? `${id}-issue` : undefined });
  const errorFor = (name: FineRuleField) => issue?.field === name ? <p id={`${id}-issue`} className="task-field-issue" role="alert">{issue.message}</p> : null;
  return <section className="fine-rules-editor form-fields">
    <label className="field">审批方式<select value={value.mode} onChange={event => onChange(event.target.value === 'all_ask' ? { mode: 'all_ask' } : defaultFineRules())}><option value="task_approved">按任务规则批准</option><option value="all_ask">全部逐项确认</option></select></label>
    {value.mode === 'task_approved' && <>
      <p className="choice-help">批准派发时一并批准本地读取、下列路径内的编辑与指定测试。其他 shell、联网和安装仍逐项确认。</p>
      <div><label className="field">可直接编辑的路径<span className="field-hint">相对工作区，每行一项；“.” 表示整个工作区，留空则编辑逐项确认</span><textarea {...field('edit_roots')} rows={2} value={value.edit_roots.join('\n')} onChange={event => onChange({ ...value, edit_roots: event.target.value.split(/\r?\n/) })}/></label>{errorFor('edit_roots')}</div>
      <div><h4 tabIndex={-1} {...field('test_commands')}>预批准的 Bash 测试命令</h4>{errorFor('test_commands')}</div>
      {value.test_commands.map((test, index) => <div className="fine-test-command" key={index}><div className="field-columns"><div><label className="field">测试 {index + 1} 的目录<input {...field(`test-directory-${index}`)} value={test.directory} onChange={event => onChange({ ...value, test_commands: value.test_commands.map((item, position) => position === index ? { ...item, directory: event.target.value } : item) })}/></label>{errorFor(`test-directory-${index}`)}</div><div><label className="field">测试 {index + 1} 的命令<input {...field(`test-command-${index}`)} value={test.command} placeholder="cargo test --locked --offline" onChange={event => onChange({ ...value, test_commands: value.test_commands.map((item, position) => position === index ? { ...item, command: event.target.value } : item) })}/></label>{errorFor(`test-command-${index}`)}</div></div><button type="button" className="text-button" onClick={() => onChange({ ...value, test_commands: value.test_commands.filter((_, position) => position !== index) })}>移除测试 {index + 1}</button></div>)}
      <button type="button" className="button secondary small" onClick={() => onChange({ ...value, test_commands: [...value.test_commands, { directory: '.', command: '' }] })}>添加测试命令</button>
      {!!value.test_commands.length && <p className="choice-help">每条命令固定在所填目录执行，目录须已存在。追加命令、更换目录或额外执行选项仍需确认；不要填写密钥。</p>}
    </>}
  </section>;
}

export type FineRulesViewProps = {
  value: FineToolRules;
  domains?: GranularApprovalDomains | null;
  preapproval?: boolean;
  committed?: boolean;
  disabled?: boolean;
  onChangeDomains?: (next: GranularApprovalDomains) => void;
};

export function FineRulesView({ value, domains, preapproval, committed, disabled, onChangeDomains }: FineRulesViewProps) {
  if (value.mode === 'all_ask') {
    return (
      <section className="fine-rules-view">
        <h4>精细工具规则</h4>
        <p>所有工具逐项确认。</p>
      </section>
    );
  }

  if (preapproval === false) {
    return (
      <section className="fine-rules-view">
        <h4>精细工具规则</h4>
        <p>该助手的工具请求都会逐项确认。</p>
      </section>
    );
  }

  const editScopeText = value.edit_roots.length
    ? value.edit_roots.map(root => root === '.' ? '整个工作区（.）' : root).join('、')
    : '无，编辑逐项确认';
  const hasTests = value.test_commands.length > 0;
  const testCommandsList = hasTests ? (
    <ul>
      {value.test_commands.map((test, index) => (
        <li key={index}><code>{test.command}</code><span> · 目录 <code>{test.directory}</code></span></li>
      ))}
    </ul>
  ) : <p>未预批准测试命令。</p>;

  if (!domains) {
    return (
      <section className="fine-rules-view">
        <h4>精细工具规则</h4>
        <p>本地读取随任务派发一并批准；编辑范围：{editScopeText}。</p>
        {testCommandsList}
        <p>其他 shell、联网、安装逐项确认。</p>
      </section>
    );
  }

  const rulesAllowed = domains.rules === 'allow_in_scope';
  const sandboxAllowed = domains.sandbox === 'allow_in_scope';

  if (onChangeDomains) {
    const controlsDisabled = !!disabled || !!committed;
    const emitDomains = (next: GranularApprovalDomains) => {
      onChangeDomains(hasTests ? next : { ...next, sandbox: 'ask' });
    };
    const allAsk = isAllAskDomains(domains);
    return (
      <section className="fine-rules-view">
        <h4>精细工具规则</h4>
        <p>
          {rulesAllowed
            ? `本地读取随任务派发一并批准；编辑范围：${editScopeText}。`
            : `本地读取与编辑均逐项确认${value.edit_roots.length ? `（已列出编辑范围：${editScopeText}）` : ''}。`}
        </p>
        {testCommandsList}
        <div className="fine-rules-domains">
          <label className="fine-domain-toggle">
            <input
              type="checkbox"
              checked={rulesAllowed}
              disabled={controlsDisabled}
              onChange={event => emitDomains({
                ...domains,
                rules: event.currentTarget.checked ? 'allow_in_scope' : 'ask',
              })}
            />
            <span>工作区内读取与列出的修改：免确认</span>
          </label>
          <label className="fine-domain-toggle">
            <input
              type="checkbox"
              checked={hasTests && sandboxAllowed}
              disabled={controlsDisabled || !hasTests}
              onChange={event => emitDomains({
                ...domains,
                sandbox: event.currentTarget.checked ? 'allow_in_scope' : 'ask',
              })}
            />
            <span>
              运行上面列出的测试命令：免确认
              {!hasTests && <small className="fine-domain-hint">未列出测试命令</small>}
            </span>
          </label>
          <div className="fine-domain-actions">
            <button
              type="button"
              className="text-button"
              disabled={controlsDisabled || allAsk}
              onClick={() => emitDomains(allAskDomains())}
            >
              全部逐项确认
            </button>
            {committed && <span className="fine-domain-status">授权已生效</span>}
          </div>
          <p className="fine-domain-fixed">调用技能、联网与安装、MCP 工具与询问：始终逐项确认。</p>
        </div>
      </section>
    );
  }

  return (
    <section className="fine-rules-view">
      <h4>精细工具规则</h4>
      <p>
        {rulesAllowed
          ? `工作区内读取与列出的修改：免确认（编辑范围：${editScopeText}）。`
          : `工作区内读取与列出的修改：逐项确认${value.edit_roots.length ? `（已列出编辑范围：${editScopeText}）` : ''}。`}
      </p>
      {hasTests ? (
        <>
          <p>运行列出的测试命令：{sandboxAllowed ? '免确认' : '逐项确认'}。</p>
          <ul>
            {value.test_commands.map((test, index) => (
              <li key={index}><code>{test.command}</code><span> · 目录 <code>{test.directory}</code></span></li>
            ))}
          </ul>
        </>
      ) : (
        <p>运行列出的测试命令：{sandboxAllowed ? '未列出测试命令' : '逐项确认（未列出测试命令）'}。</p>
      )}
      <p className="fine-domain-fixed">调用技能、联网与安装、MCP 工具与询问：始终逐项确认。</p>
    </section>
  );
}

export function RunFineRules({ run }: { run: Run }) {
  if (!run.fine_rule_grants?.length) return null;
  return (
    <details className="run-configuration">
      <summary>各修订已批准的工具规则</summary>
      {run.fine_rule_grants.map(grant => (
        <section key={grant.authorization_id}>
          <h4>修订 r{grant.revision}</h4>
          <FineRulesView value={grant.rules} domains={grant.domains ?? defaultFineDomains(grant.rules)}/>
          <p className="choice-help">授权记录：{grant.authorization_id}</p>
        </section>
      ))}
    </details>
  );
}
