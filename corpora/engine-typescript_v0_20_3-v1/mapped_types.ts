type Flags<T> = { readonly [K in keyof T]?: boolean };
type Mutable<T> = { -readonly [K in keyof T]-?: T[K] };
type State = Mutable<{ readonly count?: number; readonly title?: string }>;
export const flags: Flags<State> = { count: true };
