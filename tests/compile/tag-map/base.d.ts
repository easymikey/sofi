export interface Field extends HTMLElement { disabled: boolean; }
export default class Base extends HTMLElement {
    disabled: boolean;
    readonly immutable: number;
    private token: string;
    static version: string;
}
