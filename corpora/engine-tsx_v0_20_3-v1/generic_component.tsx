type Props<T> = { value: T; render(value: T): React.ReactNode };
export const Preview = <T,>({ value, render }: Props<T>) => (
    <div className="preview">{render(value)}</div>
);
