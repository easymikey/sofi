import Base from "./base.js";
export type Tone = "light" | "dark";
interface Changes { "picker-commit": CustomEvent<{ index: number }>; }
export declare class Picker extends Base {
    tone: Tone;
    label: string;
    addEventListener<K extends keyof Changes>(type: K, callback: (event: Changes[K]) => void): void;
    addEventListener(type: "x-picked", callback: (event: CustomEvent<{ value: string }>) => void): void;
}
