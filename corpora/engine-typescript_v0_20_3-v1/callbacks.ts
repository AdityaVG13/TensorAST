type Handler = (name: string, ...values: number[]) => void;
export const emit: Handler = (name, ...values) => {
    const total = values.reduce((sum, value) => sum + value, 0);
    console.log(name, total);
};
