export type TyleResult =
    | { type: "i64" | "u64"; value: bigint }
    | { type: "i8" | "i16" | "i32" | "u8" | "u16" | "u32" | "f32" | "f64"; value: number }
    | { type: "str" | "type" | "atom"; value: string }
    | { type: "bool"; value: boolean }
    | { type: "void"; value: null }
    | { type: "bytes"; value: Uint8Array };
export interface RunOptions {
    fuel?: number | bigint;
    /** Opt in to up to 64 KiB per stream, delivered after execution. */
    stdout?: (text: string) => void;
    stderr?: (text: string) => void;
}
export interface Program {
    run(options?: RunOptions): TyleResult;
    dispose(): void;
}
export interface Tyle {
    check(source: string): void;
    compile(source: string): Program;
    run(source: string, options?: RunOptions): TyleResult;
}
export class TyleError extends Error {
    private constructor();
    code: string;
    /** Half-open UTF-8 byte range. */
    start: number;
    end: number;
    /** Half-open UTF-16 range for text selection. */
    from: number;
    to: number;
    /** One-based line and Unicode scalar column. */
    line: number;
    column: number;
}
export function createTyle(): Promise<Tyle>;
