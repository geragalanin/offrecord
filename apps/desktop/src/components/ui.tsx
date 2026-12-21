import clsx, { type ClassValue } from "clsx";
import { Check, ChevronDown, ChevronUp, Loader2, X } from "lucide-react";
import { Dialog as D, DropdownMenu as DM, Popover as P, Select as S, Switch as Sw } from "radix-ui";
import {
  type ButtonHTMLAttributes,
  createContext,
  Fragment,
  forwardRef,
  type InputHTMLAttributes,
  type ReactNode,
  type Ref,
  type RefObject,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { twMerge } from "tailwind-merge";

export { clsx };

/**
 * Joins a component's own classes with the caller's, which come last and win:
 * `<Input className="h-7">` is 28px high. With clsx alone both `h-7` and the
 * default `h-8` stay, and the order of Tailwind's stylesheet picks one, so
 * every component here that takes a `className` joins it with this.
 */
const cn = (...classes: ClassValue[]) => twMerge(clsx(classes));

type Variant = "primary" | "secondary" | "ghost" | "danger";
type Size = "sm" | "md" | "icon";

const variants: Record<Variant, string> = {
  primary: "bg-primary text-primary-fg hover:opacity-90",
  secondary: "border border-border bg-bg text-fg hover:bg-subtle",
  ghost: "text-fg-muted hover:bg-subtle hover:text-fg",
  danger: "border border-border bg-bg text-danger hover:bg-subtle",
};
const sizes: Record<Size, string> = {
  sm: "h-7 px-2.5 text-[13px] gap-1.5",
  md: "h-8 px-3 text-[13px] gap-2",
  icon: "h-8 w-8 justify-center",
};

export const Button = forwardRef<
  HTMLButtonElement,
  ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant; size?: Size; loading?: boolean }
>(
  (
    { variant = "secondary", size = "md", loading, className, children, disabled, ...rest },
    ref,
  ) => (
    <button
      ref={ref}
      type="button"
      disabled={disabled || loading}
      className={cn(
        "inline-flex shrink-0 items-center rounded-md font-medium transition-colors disabled:cursor-default disabled:opacity-50",
        variants[variant],
        sizes[size],
        className,
      )}
      {...rest}
    >
      {loading ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : null}
      {children}
    </button>
  ),
);
Button.displayName = "Button";

/**
 * A text field's look. Focus darkens the 1px border and grows a soft, flat
 * ring out of it, lighter than the keyboard ring buttons get. `bare` has
 * neither, for a field its container already frames (a picker's search line).
 */
function field(bare: boolean | undefined) {
  return clsx(
    "selectable w-full text-[13px] text-fg outline-none placeholder:text-fg-subtle",
    bare
      ? "bg-transparent"
      : "rounded-md border border-border bg-bg ring-0 ring-field-ring transition-[border-color,box-shadow] duration-150 ease-out hover:border-border-strong focus:border-fg-subtle focus:ring-3",
  );
}

export const Input = forwardRef<
  HTMLInputElement,
  InputHTMLAttributes<HTMLInputElement> & { bare?: boolean }
>(({ className, bare, ...rest }, ref) => (
  <input ref={ref} className={cn(field(bare), "h-8 px-2.5", className)} {...rest} />
));
Input.displayName = "Input";

export function Textarea(props: React.ComponentProps<"textarea"> & { bare?: boolean }) {
  const { className, bare, ...rest } = props;
  return <textarea className={cn(field(bare), "px-2.5 py-2", className)} {...rest} />;
}

export function Spinner({ className }: { className?: string }) {
  return <Loader2 className={cn("h-3.5 w-3.5 animate-spin", className)} />;
}

export function Badge({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1 rounded-full border border-border px-2 py-0.5 text-[11px] font-medium text-fg-muted",
        className,
      )}
    >
      {children}
    </span>
  );
}

export function Switch({
  checked,
  onChange,
  disabled,
  label,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  disabled?: boolean;
  label?: string;
}) {
  return (
    <Sw.Root
      checked={checked}
      onCheckedChange={onChange}
      disabled={disabled}
      aria-label={label}
      className="relative h-5 w-9 shrink-0 rounded-full bg-muted transition-colors data-[state=checked]:bg-primary disabled:opacity-50"
    >
      <Sw.Thumb className="block h-4 w-4 translate-x-0.5 rounded-full bg-bg transition-transform data-[state=checked]:translate-x-[18px]" />
    </Sw.Root>
  );
}

export interface Option {
  value: string;
  label: string;
  hint?: string;
  /** How it stands, in a word or two at the end of the line. */
  state?: string;
  /** A line above sets it apart from the options before it. */
  divided?: boolean;
  /** It does something, such as open a dialog, and is never the value. */
  action?: boolean;
  disabled?: boolean;
}

/**
 * A list or a menu gives the focus back to its button once it is closed, and
 * would take it from a dialog that opened in the meantime. What was picked runs
 * after that.
 */
function useAfterClose() {
  const isOpen = useRef(false);
  const picked = useRef<(() => void) | null>(null);
  return {
    onOpenChange: (open: boolean) => {
      isOpen.current = open;
    },
    onCloseAutoFocus: () => {
      const run = picked.current;
      picked.current = null;
      run?.();
    },
    /** At once when nothing is open: a letter picks from a closed list, too. */
    run: (action: () => void) => {
      if (isOpen.current) picked.current = action;
      else action();
    },
  };
}

/** Radix Select; the empty string stands for "no value" (Auto/Default). */
export function Select({
  value,
  onChange,
  options,
  className,
  ariaLabel,
  onCloseAutoFocus,
  ref,
}: {
  value: string;
  /** Also called with the value of an option that is an `action`. */
  onChange: (v: string) => void;
  options: Option[];
  className?: string;
  ariaLabel?: string;
  /** The list gives focus back to its button; prevent that to focus something else. */
  onCloseAutoFocus?: (e: Event) => void;
  /** The button of the list. */
  ref?: Ref<HTMLButtonElement>;
}) {
  const EMPTY = "__none__";
  const current = options.find((o) => o.value === value);
  const id = useId();
  const afterClose = useAfterClose();
  return (
    <S.Root
      value={value === "" ? EMPTY : value}
      onOpenChange={afterClose.onOpenChange}
      onValueChange={(v) => {
        const isAction = options.some((o) => o.value === v && o.action);
        if (isAction) afterClose.run(() => onChange(v));
        else onChange(v === EMPTY ? "" : v);
      }}
    >
      <S.Trigger
        ref={ref}
        aria-label={ariaLabel}
        className={cn(
          "inline-flex h-8 min-w-0 items-center justify-between gap-2 rounded-md border border-border bg-bg px-2.5 text-[13px] text-fg hover:bg-subtle",
          className,
        )}
      >
        <span className="truncate">{current?.label ?? "Select…"}</span>
        <ChevronDown className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
      </S.Trigger>
      <S.Portal>
        <S.Content
          position="popper"
          sideOffset={4}
          onCloseAutoFocus={(e) => {
            afterClose.onCloseAutoFocus();
            onCloseAutoFocus?.(e);
          }}
          className="z-50 max-h-[min(26rem,var(--radix-select-content-available-height))] min-w-[var(--radix-select-trigger-width)] max-w-[min(26rem,var(--radix-select-content-available-width))] overflow-hidden rounded-lg border border-border bg-bg"
        >
          {/* The list has no scroll bar: these say that it goes on. */}
          <S.ScrollUpButton className="flex h-5 shrink-0 items-center justify-center text-fg-subtle">
            <ChevronUp className="h-3.5 w-3.5" />
          </S.ScrollUpButton>
          <S.Viewport className="p-1">
            {options.map((o, i) => {
              const [state, hint] = [o.state && `${id}-${i}-state`, o.hint && `${id}-${i}-hint`];
              return (
                <Fragment key={o.value || EMPTY}>
                  {o.divided ? <S.Separator className="my-1 h-px bg-border" /> : null}
                  <S.Item
                    value={o.value === "" ? EMPTY : o.value}
                    disabled={o.disabled}
                    // Radix names an option by its label alone.
                    aria-describedby={[state, hint].filter(Boolean).join(" ") || undefined}
                    className="relative flex cursor-default select-none flex-col rounded-md py-1.5 pr-7 pl-2.5 text-[13px] text-fg outline-none data-[disabled]:opacity-40 data-[highlighted]:bg-subtle"
                  >
                    <span className="flex items-baseline justify-between gap-6">
                      <span className="truncate">
                        <S.ItemText>{o.label}</S.ItemText>
                      </span>
                      {o.state ? (
                        <span id={state} className="shrink-0 text-[11px] text-fg-muted">
                          {o.state}
                        </span>
                      ) : null}
                    </span>
                    {o.hint ? (
                      <span id={hint} className="truncate text-[11px] text-fg-subtle">
                        {o.hint}
                      </span>
                    ) : null}
                    <S.ItemIndicator className="absolute top-2 right-2">
                      <Check className="h-3.5 w-3.5" />
                    </S.ItemIndicator>
                  </S.Item>
                </Fragment>
              );
            })}
          </S.Viewport>
          <S.ScrollDownButton className="flex h-5 shrink-0 items-center justify-center text-fg-subtle">
            <ChevronDown className="h-3.5 w-3.5" />
          </S.ScrollDownButton>
        </S.Content>
      </S.Portal>
    </S.Root>
  );
}

export function Segmented<T extends string>({
  value,
  onChange,
  options,
}: {
  value: T;
  onChange: (v: T) => void;
  options: { value: T; label: string }[];
}) {
  return (
    <div className="inline-flex shrink-0 rounded-md bg-subtle p-0.5">
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          aria-pressed={value === o.value}
          onClick={() => onChange(o.value)}
          className={clsx(
            "h-7 rounded-[6px] px-3 text-[13px] font-medium transition-colors",
            value === o.value ? "bg-bg text-fg ring-1 ring-border" : "text-fg-muted hover:text-fg",
          )}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

/** Pill tabs (like the reference designs). */
export function PillTabs<T extends string>({
  value,
  onChange,
  tabs,
}: {
  value: T;
  onChange: (v: T) => void;
  tabs: { value: T; label: string; count?: number }[];
}) {
  return (
    <div className="flex gap-1.5" role="tablist">
      {tabs.map((t) => (
        <button
          key={t.value}
          type="button"
          role="tab"
          aria-selected={value === t.value}
          onClick={() => onChange(t.value)}
          className={clsx(
            "h-7 rounded-full px-3 text-[13px] font-medium transition-colors",
            value === t.value
              ? "bg-primary text-primary-fg"
              : "border border-border text-fg-muted hover:text-fg",
          )}
        >
          {t.label}
          {t.count != null ? <span className="ml-1.5 opacity-60">{t.count}</span> : null}
        </button>
      ))}
    </div>
  );
}

export function Dialog({
  open,
  onOpenChange,
  title,
  description,
  children,
  footer,
  width = "max-w-md",
  returnTo,
}: {
  open: boolean;
  onOpenChange: (v: boolean) => void;
  title: string;
  description?: ReactNode;
  children?: ReactNode;
  footer?: ReactNode;
  width?: string;
  /** What gets the focus when the button that opened the dialog is gone after it. */
  returnTo?: RefObject<HTMLElement | null>;
}) {
  // What had the focus when it opened gets it back. Radix looks for that only
  // when a field of the dialog has the focus already.
  const [wasOpen, setWasOpen] = useState(false);
  const [opener, setOpener] = useState<Element | null>(null);
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) setOpener(document.activeElement);
  }
  return (
    <D.Root open={open} onOpenChange={onOpenChange}>
      <D.Portal>
        <D.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <D.Content
          onCloseAutoFocus={(e) => {
            const isThere = opener instanceof HTMLElement && opener.isConnected;
            const back = isThere ? opener : returnTo?.current;
            if (!back) return;
            e.preventDefault();
            // The page may have been scrolled to something else meanwhile.
            back.focus({ preventScroll: true });
          }}
          className={clsx(
            "fixed top-1/2 left-1/2 z-50 w-[calc(100%-2rem)] -translate-x-1/2 -translate-y-1/2 rounded-xl border border-border bg-bg p-5 outline-none",
            width,
          )}
        >
          <div className="mb-3 flex items-start justify-between gap-4">
            <div className="min-w-0 wrap-anywhere">
              <D.Title className="text-[15px] font-semibold">{title}</D.Title>
              {description ? (
                <D.Description className="mt-1 text-[13px] text-fg-muted">
                  {description}
                </D.Description>
              ) : (
                <D.Description className="sr-only">{title}</D.Description>
              )}
            </div>
            <D.Close asChild>
              <Button variant="ghost" size="icon" aria-label="Close" className="-mt-1 -mr-2">
                <X className="h-4 w-4" />
              </Button>
            </D.Close>
          </div>
          {children}
          {footer ? <div className="mt-5 flex justify-end gap-2">{footer}</div> : null}
        </D.Content>
      </D.Portal>
    </D.Root>
  );
}

/** The menu that an item or the list of them belongs to. */
const MenuContext = createContext<ReturnType<typeof useAfterClose> | null>(null);

export const Menu = {
  Root({ children }: { children: ReactNode }) {
    const afterClose = useAfterClose();
    return (
      <MenuContext.Provider value={afterClose}>
        <DM.Root onOpenChange={afterClose.onOpenChange}>{children}</DM.Root>
      </MenuContext.Provider>
    );
  },
  Trigger: DM.Trigger,
  Content({ children, align = "end" }: { children: ReactNode; align?: "start" | "end" }) {
    const menu = useContext(MenuContext);
    return (
      <DM.Portal>
        <DM.Content
          align={align}
          sideOffset={4}
          onCloseAutoFocus={menu?.onCloseAutoFocus}
          className="z-50 min-w-44 rounded-lg border border-border bg-bg p-1"
        >
          {children}
        </DM.Content>
      </DM.Portal>
    );
  },
  Item({
    children,
    onSelect,
    danger,
    disabled,
  }: {
    children: ReactNode;
    onSelect: () => void;
    danger?: boolean;
    disabled?: boolean;
  }) {
    const menu = useContext(MenuContext);
    return (
      <DM.Item
        onSelect={() => (menu ? menu.run(onSelect) : onSelect())}
        disabled={disabled}
        className={clsx(
          "flex cursor-default items-center gap-2 rounded-md px-2.5 py-1.5 text-[13px] outline-none data-[disabled]:opacity-40 data-[highlighted]:bg-subtle",
          danger ? "text-danger" : "text-fg",
        )}
      >
        {children}
      </DM.Item>
    );
  },
  Separator() {
    return <DM.Separator className="my-1 h-px bg-border" />;
  },
};

export const Popover = {
  Root: P.Root,
  Trigger: P.Trigger,
  Content({
    children,
    align = "start",
    className,
  }: {
    children: ReactNode;
    align?: "start" | "end";
    className?: string;
  }) {
    return (
      <P.Portal>
        <P.Content
          align={align}
          sideOffset={4}
          collisionPadding={8}
          className={cn("z-50 rounded-lg border border-border bg-bg outline-none", className)}
        >
          {children}
        </P.Content>
      </P.Portal>
    );
  },
};

export function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="flex items-start justify-between gap-8 border-b border-border py-4 last:border-b-0">
      <div className="min-w-0">
        <div className="text-[13px] font-medium">{label}</div>
        {hint ? <div className="mt-0.5 text-[12px] text-fg-muted">{hint}</div> : null}
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  );
}

export function Notice({
  children,
  tone = "neutral",
  className,
}: {
  children: ReactNode;
  tone?: "neutral" | "danger";
  className?: string;
}) {
  return (
    <div
      className={cn(
        "selectable rounded-lg border border-border bg-subtle px-3 py-2 text-[13px]",
        tone === "danger" ? "text-danger" : "text-fg-muted",
        className,
      )}
    >
      {children}
    </div>
  );
}

/** Copies text with a short "Copied" confirmation. */
export function CopyButton({
  text,
  label = "Copy",
  disabled,
}: {
  text: string;
  label?: string;
  disabled?: boolean;
}) {
  const [done, setDone] = useStateTimeout();
  return (
    <Button
      size="sm"
      disabled={disabled}
      onClick={() => {
        void navigator.clipboard.writeText(text);
        setDone();
      }}
    >
      {done ? <Check className="h-3.5 w-3.5" /> : null}
      {done ? "Copied" : label}
    </Button>
  );
}

function useStateTimeout(ms = 1500): [boolean, () => void] {
  const [on, setOn] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  return [
    on,
    () => {
      setOn(true);
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setOn(false), ms);
    },
  ];
}
