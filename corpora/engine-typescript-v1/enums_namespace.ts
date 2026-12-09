export enum Level { Debug = 10, Info = 20, Error = 40 }
export namespace Logging {
    export const defaultLevel: Level = Level.Info;
    export function enabled(level: Level): boolean { return level >= defaultLevel; }
}
