type Item = { id: string; name: string };
export const List = ({ items }: { items: Item[] }) => (
    <ul className="items">{items.map(item => <li key={item.id}>{item.name}</li>)}</ul>
);
