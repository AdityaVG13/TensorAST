type Props = { title: string; [key: string]: unknown };
export function Panel({ title, ...props }: Props) {
    return <section {...props} data-panel={true}><header>{title}</header></section>;
}
