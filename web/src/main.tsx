import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App';
import { HintProvider } from './ui/Hint';
import './styles.css';

/** Keep a first-paint theme even if the head bootstrap script could not run; no app imports, so no cycles. */
function resolveInitialTheme(): 'light' | 'dark' {
  try {
    const choice = window.localStorage.getItem('prismlab:appearance');
    if (choice === 'light' || choice === 'dark') return choice;
  } catch { /* Ignore unavailable storage. */ }
  try {
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  } catch {
    return 'light';
  }
}

if (!document.documentElement.dataset.theme) {
  document.documentElement.dataset.theme = resolveInitialTheme();
}

createRoot(document.getElementById('root')!).render(<StrictMode><HintProvider><App /></HintProvider></StrictMode>);
