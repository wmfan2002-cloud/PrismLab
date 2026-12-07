import type { NativeHeaderObservation } from '../api';

const REASON = {
  unread: '原配置读取未完成', unsupported_format: '本次配置格式尚未取得准确请求头', selection_unknown: '原生有效提供方尚未确认',
  dynamic_value: '动态请求头的实际值尚未取得', invalid_header_value: '原请求头格式需要核对', limit_exceeded: '原配置或请求头超出观察容量',
  project_layer_unconfirmed: '项目配置层是否生效尚未收到原生确认',
} as const;

export default function NativeHeaderCaptureNotice({ value }: { value?: NativeHeaderObservation | null }) {
  if (!value?.gaps.length) return null;
  const layers = value.project_layers ?? [];
  const readLabel = { absent: '文件不存在', read: '已读取来源', unread: '读取未完成', not_observed: '未完成观察' };
  return <div className="native-header-capture"><p className="choice-help" role="status">请求头观察：{value.gaps.map(gap => REASON[gap] ?? gap).join('；')}。原生错误详情已隐藏，错误码继续保留；可在此实例的配置来源中核对。</p>{layers.length > 0 && <details><summary>Codex 项目配置层</summary><ul>{layers.map(layer => <li key={layer.distance_from_cwd}>{layer.distance_from_cwd === 0 ? '当前工作目录' : `上溯 ${layer.distance_from_cwd} 层`} · .codex/config.toml · {readLabel[layer.read]}{layer.gaps.length > 0 && ` · ${layer.gaps.map(gap => REASON[gap] ?? gap).join('；')}`}</li>)}</ul></details>}</div>;
}
