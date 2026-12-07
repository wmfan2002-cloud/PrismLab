import { useEffect, useState } from 'react';
import { Notice, errorDetail } from '../ui';
import { sanitizeSvg } from './safeSvg';

export default function StaticSvg({ source, title }: { source: string; title: string }) {
  const [image, setImage] = useState<{ source: string; url: string } | null>(null); const [failure, setFailure] = useState<{ summary: string; detail: string } | null>(null);
  const [size, setSize] = useState<'fit' | 'original'>('fit');
  useEffect(() => {
    let url: string | undefined;
    setSize('fit');
    try { url = URL.createObjectURL(new Blob([sanitizeSvg(source)], { type: 'image/svg+xml' })); setImage({ source, url }); setFailure(null); }
    catch (failed) {
      setImage(null);
      // sanitizeSvg's own Chinese sentence already says what to do; any other failure keeps its raw text behind 「详情」.
      const known = failed instanceof Error && /[\u4e00-\u9fff]/.test(failed.message) ? failed.message : '';
      setFailure({ summary: known || 'SVG 预览失败，请切到源码查看。', detail: errorDetail(failed) });
    }
    return () => { if (url) URL.revokeObjectURL(url); };
  }, [source]);
  return failure ? <Notice compact tone="warning" detail={failure.detail}>{failure.summary}</Notice> : image?.source === source ? <figure className="static-svg">
    <figcaption className="static-svg-controls"><div className="segmented" role="group" aria-label="SVG 显示尺寸"><button type="button" aria-pressed={size === 'fit'} onClick={() => setSize('fit')}>适应宽度</button><button type="button" aria-pressed={size === 'original'} onClick={() => setSize('original')}>原尺寸</button></div></figcaption>
    <div className="static-svg-viewport" data-size={size} tabIndex={size === 'original' ? 0 : undefined} role="region" aria-label={`${title} · ${size === 'original' ? '原尺寸' : '适应宽度'}`}><img src={image.url} alt={title}/></div>
  </figure> : <p className="choice-help" role="status">正在准备 SVG…</p>;
}
