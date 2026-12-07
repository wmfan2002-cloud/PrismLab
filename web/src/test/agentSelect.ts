import { fireEvent, screen, within } from '@testing-library/react';

/** Exercise the visible branded selector, never a hidden native select or a component state setter. */
export function selectAgent(label: string, value: string) {
  const trigger = screen.getByRole('combobox', { name: label });
  if (trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
  const list = screen.getByRole('listbox', { name: label });
  const option = within(list).getAllByRole('option').find(item => item.getAttribute('data-value') === value);
  if (!option) throw new Error(`No visible choice for ${label}: ${value}`);
  fireEvent.click(option);
}
