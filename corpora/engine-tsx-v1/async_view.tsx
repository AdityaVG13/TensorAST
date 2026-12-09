export async function Profile({ id }: { id: string }) {
    const response = await fetch(`/users/${id}`);
    const user = await response.json() as { name: string };
    return <article><h2>{user.name}</h2></article>;
}
