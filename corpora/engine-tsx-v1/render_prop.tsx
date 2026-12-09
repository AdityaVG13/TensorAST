type Props = { children: (value: number) => React.ReactNode };
export function Measure({ children }: Props) { return <div>{children(42)}</div>; }
export const Example = () => <Measure>{value => <strong>{value}</strong>}</Measure>;
