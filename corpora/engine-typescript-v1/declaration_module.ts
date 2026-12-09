declare module "virtual:settings" {
    export interface Settings { readonly root: string; debug?: boolean }
    export const settings: Settings;
    export default settings;
}
