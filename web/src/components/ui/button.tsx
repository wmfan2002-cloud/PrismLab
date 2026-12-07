// Adapted from shadcn/ui's MIT-licensed new-york Button; see THIRD_PARTY_NOTICES.md.
import type { ComponentProps } from 'react';
import { Slot } from '@radix-ui/react-slot';
import { cva, type VariantProps } from 'class-variance-authority';
import { cn } from '../../lib/utils';

// Mirrors `.button` in styles/components.css: ink primary, --control-height / --control-height-sm high (32/28px), 8px
// radius, 14/13px medium text, 44px touch height on phones and coarse pointers; disabled keeps its own colours at 40% opacity.
// These utilities sit in the last cascade layer, so they decide.
const buttonVariants = cva(
  'inline-flex shrink-0 items-center justify-center gap-2 rounded-[var(--radius-sm)] border border-transparent font-medium leading-tight whitespace-nowrap transition-[background-color,border-color,color,box-shadow,transform] duration-150 enabled:not-aria-disabled:active:translate-y-px focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-40 aria-disabled:opacity-40 aria-disabled:cursor-not-allowed [&_svg]:shrink-0',
  {
    variants: {
      variant: {
        default: 'border-action bg-action text-action-foreground enabled:not-aria-disabled:hover:border-action-hover enabled:not-aria-disabled:hover:bg-action-hover',
        outline: 'border-border bg-raised text-foreground enabled:not-aria-disabled:hover:bg-muted',
        ghost: 'bg-transparent text-muted-foreground enabled:not-aria-disabled:hover:bg-muted enabled:not-aria-disabled:hover:text-foreground',
        destructive: 'border-destructive bg-destructive text-destructive-contrast enabled:not-aria-disabled:hover:border-destructive-hover enabled:not-aria-disabled:hover:bg-destructive-hover',
        'destructive-ghost': 'bg-transparent text-destructive-foreground enabled:not-aria-disabled:hover:bg-destructive-soft',
      },
      size: {
        default: 'min-h-[var(--control-height)] px-4 text-[length:var(--text-ui)] max-[760px]:min-h-11 pointer-coarse:min-h-11',
        sm: 'min-h-[var(--control-height-sm)] gap-1.5 px-3 text-[length:var(--text-ui)] max-[760px]:min-h-11 pointer-coarse:min-h-11',
        icon: 'size-[var(--control-height)] p-0 max-[760px]:size-11 pointer-coarse:size-11',
      },
    },
    defaultVariants: { variant: 'default', size: 'default' },
  },
);

export function Button({ className, variant, size, asChild = false, ...props }: ComponentProps<'button'> & VariantProps<typeof buttonVariants> & { asChild?: boolean }) {
  const Component = asChild ? Slot : 'button';
  return <Component data-slot="button" className={cn(buttonVariants({ variant, size, className }))} {...props}/>;
}
