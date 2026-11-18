import type { ListConfig } from './types.js';
import { UiElement } from './ui-base.js';
/**
 * A list of items.
 *
 * @fires {CustomEvent<{ index: number }>} ui-select - Fired when an item is chosen.
 * @slot - Extra content after the items.
 * @csspart item - One item.
 */
export declare class UiList extends UiElement {
    static styles: import("lit").CSSResult;
    /** The items to show. */
    items: string[];
    /** How the list lays itself out. */
    config: ListConfig;
    /** The chosen item; set from JavaScript only. */
    selected: number;
    render(): import("lit-html").TemplateResult<1>;
}
