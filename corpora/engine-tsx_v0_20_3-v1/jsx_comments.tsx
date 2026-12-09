export function Layout() {
    return <main>
        {/* Navigation remains visible while editing. */}
        <nav><a href="/">Home &amp; Help</a></nav>
        <article data-kind='editor'>Ready</article>
    </main>;
}
