import { Fragment } from "react";
export function Status({ count }: { count: number }) {
    return <><h1>Status</h1><Fragment><strong>{count}</strong> items</Fragment></>;
}
