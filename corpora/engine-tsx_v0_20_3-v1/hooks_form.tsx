import { useState } from "react";
export function Search() {
    const [query, setQuery] = useState<string>("");
    return <form onSubmit={event => event.preventDefault()}>
        <input value={query} onChange={event => setQuery(event.target.value)} />
        <output>{query.length}</output>
    </form>;
}
