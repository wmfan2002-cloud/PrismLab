import { materialCategoryLabel } from './presentation';
import type { MaterialView } from './types';

export type MaterialFilters = { search: string; kind: string; category: string };
export const EMPTY_MATERIAL_FILTERS: MaterialFilters = { search: '', kind: '', category: '' };
export const hasMaterialFilters = (filters: MaterialFilters) => !!filters.search.trim() || !!filters.kind || !!filters.category;

export function matchesMaterialSearch(item: MaterialView, search: string) {
  const query = search.trim().toLocaleLowerCase();
  return !query || `${item.title} ${item.category} ${materialCategoryLabel(item.category)} ${item.tags.join(' ')}`.toLocaleLowerCase().includes(query);
}

export function matchesMaterialFilters(item: MaterialView, filters: MaterialFilters) {
  return (!filters.kind || item.kind === filters.kind) && (!filters.category || item.category === filters.category) && matchesMaterialSearch(item, filters.search);
}
