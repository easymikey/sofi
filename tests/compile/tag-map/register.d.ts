import type { Picker as Widget } from "./index.js";
import * as ns from "./base.js";
type Props = { label: string } & { level: number };
declare class Panel extends ns.default implements Props {
    accessor open: boolean;
    get checked(): boolean;
    set checked(value: boolean);
}
declare global {
    interface HTMLElementTagNameMap {
        "x-picker": Widget;
        "x-field": import("./base.js").Field;
        "x-widget": Panel;
    }
}
