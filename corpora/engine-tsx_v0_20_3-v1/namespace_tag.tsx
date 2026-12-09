declare namespace UI { function Label(props: { text: string }): JSX.Element; }
export function Header() {
    return <header><UI.Label text="Workspace" /><input readOnly /></header>;
}
