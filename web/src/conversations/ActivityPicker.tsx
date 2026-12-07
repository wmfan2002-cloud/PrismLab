import { ArrowUpRight } from 'lucide-react';
import type { Requirements } from '../api';
import { Button, Modal, ModalFooter } from '../ui';

type Activity = { id: string; name: string; purpose: string; inputs: string; requirements: Requirements };
/** Optional single-task starting points, not a stage enum or an execution pipeline. */
export const ACTIVITIES: Activity[] = [
  { id: 'explore', name: '调研与问题澄清', purpose: '找清值得解决的问题和关键未知项', inputs: '目标、已有材料与资源限制', requirements: { goal: '', work_scope: '围绕当前问题调研和核对已有依据，记录尚未解决的关键问题；不自动开展实验或扩大范围。', deliverables: ['问题边界与已有证据', '可追溯的来源和下一步判断'], acceptance_criteria: ['关键判断有可核对来源', '区分已有事实、推断与待验证假设'] } },
  { id: 'methods', name: '路线与方法比较', purpose: '比较候选方案，选定验证方向', inputs: '候选路线、基线与实际约束', requirements: { goal: '', work_scope: '在明确的资源和评价条件下比较技术路线或研究方法，提出推荐及最小验证方案。', deliverables: ['候选方案比较及推荐', '验证条件、指标与资源要求'], acceptance_criteria: ['比较条件一致，说明推荐与淘汰的依据', '推荐方案具有可执行的验证路径'] } },
  { id: 'code', name: '原型与代码', purpose: '实现一个能检查、能使用的变化', inputs: '接口或方法约定、代码与环境版本', requirements: { goal: '', work_scope: '按约定实现代码或原型，保留无关改动，完成受影响的调用与必要错误处理。', deliverables: ['可用代码与必要使用说明', '对应版本的测试和检查记录'], acceptance_criteria: ['约定入口与关键行为可用', '覆盖受影响的正常路径和错误条件'] } },
  { id: 'experiment', name: '实验与验证', purpose: '用对照和实际结果检验假设', inputs: '指定代码与数据版本、指标、条件和预算', requirements: { goal: '', work_scope: '在已授权条件和预算内执行指定验证，保留配置、原始结果、失败和未完成项。', deliverables: ['实验条件与原始结果', '指标、对照和局限'], acceptance_criteria: ['配置与输入版本可追溯', '比较条件、单位和计算口径明确'] } },
  { id: 'figures', name: '分析与图表', purpose: '把结果变成可检查的解释', inputs: '结果版本、计算口径与拟回答的问题', requirements: { goal: '', work_scope: '基于指定结果进行分析和制图，保留计算及生成方法，不用缺失数据补造结论。', deliverables: ['分析与图表', '生成方法及输入版本'], acceptance_criteria: ['数值和图表能追到原始输入', '单位、比较条件、图注与结论一致'] } },
  { id: 'writing', name: '写作与修订', purpose: '组织论证，完成稿件或修改', inputs: '稿件、证据、图表版本与修改要求', requirements: { goal: '', work_scope: '围绕指定内容撰写或修订，维护论断与证据对应，发现实验缺口时提出具体补充任务。', deliverables: ['稿件新版本', '重要修改与剩余证据缺口'], acceptance_criteria: ['关键论断有对应依据', '正文、图表与引用版本一致'] } },
  { id: 'review', name: '审查与补证据', purpose: '核对交付，找到具体问题', inputs: '要求修订、交付版本与已有检查', requirements: { goal: '', work_scope: '独立核对指定交付是否满足要求，指出反例、证据缺口及受影响的结论。', deliverables: ['逐项判断及其依据', '需要返工或补证据的具体工作'], acceptance_criteria: ['每项问题指向材料或可执行检查', '文件存在、运行成功与结论成立分别判断'] } },
  { id: 'maintain', name: '发布与维护', purpose: '交付可用版本，处理使用反馈', inputs: '候选版本、使用条件、变更影响与恢复办法', requirements: { goal: '', work_scope: '在明确授权的目标范围内准备交付或处理反馈，涉及发布、安装或额外资源时先核对授权。', deliverables: ['交付或修复内容与使用说明', '检查记录、已知限制与恢复办法'], acceptance_criteria: ['实际使用入口可用', '交付后的状态和恢复路径有据可查'] } },
];

export default function ActivityPicker({ onSelect, onClose }: { onSelect: (requirements: Requirements) => void; onClose: () => void }) {
  return <Modal title="从活动开始" wide onClose={onClose}><div className="modal-body"><p className="form-intro">选一个起点，再改目标、范围、交付与完成标准。</p><div className="activity-library">{ACTIVITIES.map(activity => <button key={activity.id} type="button" onClick={() => onSelect(structuredClone(activity.requirements))}><strong>{activity.name}<ArrowUpRight size={16} aria-hidden="true"/></strong><span>{activity.purpose}</span><small>准备材料：{activity.inputs}</small></button>)}</div></div><ModalFooter><Button onClick={onClose}>返回</Button><Button variant="primary" onClick={() => onSelect({ goal: '', work_scope: '', deliverables: [], acceptance_criteria: [] })}>空白任务</Button></ModalFooter></Modal>;
}
