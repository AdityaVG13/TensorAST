export function Documentation() {
    const version = "1.0" as const;
    return <section>
        <h1>Editor {version}</h1>
        Text with <em>inline emphasis</em> and {' '}spacing.
        <pre>{`usage: editor --open`}</pre>
    </section>;
}
