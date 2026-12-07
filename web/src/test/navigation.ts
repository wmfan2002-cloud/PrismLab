import { fireEvent, screen, within } from '@testing-library/react';

/** Exercise the visible navigation UI instead of querying hidden child navigation. */
export function openNavigationSection(label: '对话' | '工作台' | '设置') {
  const nav = screen.queryByRole('complementary', { name: '主导航' });
  if (!nav) return;
  const trigger = within(nav).queryByRole('button', { name: label });
  if (trigger && trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
}
export function navigateTo(label: string) {
  if (label === '主聊天' && screen.queryByRole('button', { name: '返回对话' })) {
    fireEvent.click(screen.getByRole('button', { name: '返回对话' }));
    return;
  }
  const nav = screen.getByRole('complementary', { name: '主导航' });
  if (label === '管理渠道' || label === '设置') {
    const legacy = screen.queryByRole('navigation', { name: '设置导航' });
    const container = legacy ?? within(nav).queryByRole('navigation', { name: /工作台与(设置|全局入口)/ }) ?? nav;
    fireEvent.click(within(container).getByRole('button', { name: '设置' }));
    return;
  }
  if (label === '项目入口') {
    const brand = within(nav).queryByRole('button', { name: '返回项目入口' }) ?? within(nav).queryByRole('button', { name: '项目入口' });
    if (brand) { fireEvent.click(brand); return; }
  }
  if (label === '资源库' || label === '用量统计') {
    const direct = within(nav).queryByRole('button', { name: label });
    if (direct) { fireEvent.click(direct); return; }
  }
  if (label === '监控工作台' || label === '项目进展') {
    const direct = within(nav).queryByRole('button', { name: /监控工作台|项目进展/ });
    if (direct) { fireEvent.click(direct); return; }
  }
  openNavigationSection(label === '主聊天' || label === '项目入口' ? '对话' : '工作台');
  if (label === 'Lab 会话' || label === '工作区信息') {
    const summary = screen.queryByText('记录与信息', { selector: 'summary' });
    if (summary && !(summary.parentElement as HTMLDetailsElement).open) fireEvent.click(summary);
  }
  const direct = within(nav).queryByRole('button', { name: label });
  if (direct) { fireEvent.click(direct); return; }
  const paletteBtn = within(nav).queryByRole('button', { name: '打开全局搜索与命令面板' });
  if (paletteBtn) {
    fireEvent.click(paletteBtn);
    const dialog = screen.getByRole('dialog');
    const option = within(dialog).queryByRole('option', { name: new RegExp(label) })
      ?? within(dialog).queryByRole('button', { name: new RegExp(label) });
    if (option) { fireEvent.click(option); return; }
  }
  fireEvent.click(within(nav).getByRole('button', { name: label }));
}
export function openChatTools() {
  const trigger = screen.getByRole('button', { name: '对话工具' });
  if (trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
}
export function openInstanceConfiguration() {
  const heading = screen.queryByText('模型与配置');
  if (!heading) return;
  const details = heading.closest('details') as HTMLDetailsElement | null;
  if (details && !details.open) fireEvent.click(details.querySelector('summary')!);
}
export function clickChatTool(label: string) {
  if (label === '资料与成果') {
    chooseContext('资料');
    const manage = screen.queryByRole('button', { name: '管理资料' });
    if (manage) fireEvent.click(manage);
    return;
  }
  openChatTools();
  fireEvent.click(screen.getByRole('button', { name: label }));
}
export function chooseContext(label: string) {
  const trigger = screen.queryByRole('button', { name: '打开右栏' })
    ?? screen.queryByRole('button', { name: '收起右栏' })
    ?? screen.getByRole('button', { name: '任务与资料' });
  if (trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
  if (label === '固定资料') {
    const resume = screen.queryByRole('button', { name: '继续阅读' });
    if (resume) fireEvent.click(resume);
    return;
  }
  const group = screen.queryByRole('group', { name: '协作内容' });
  if (group) {
    const viewName = label === '本对话资料' ? '资料' : label;
    const btn = within(group).queryByRole('button', { name: viewName });
    if (btn) { fireEvent.click(btn); return; }
  }
  const target = label === '资料' ? '本对话资料' : label;
  fireEvent.click(screen.getByRole('button', { name: target }));
}
