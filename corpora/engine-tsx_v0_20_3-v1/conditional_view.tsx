type Props = { loading: boolean; error?: Error; children: React.ReactNode };
export const Result = ({ loading, error, children }: Props) => {
    if (loading) return <span aria-busy="true">Loading</span>;
    return error ? <p role="alert">{error.message}</p> : <section>{children}</section>;
};
