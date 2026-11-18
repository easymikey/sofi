import { LitElement } from 'lit';
export type InteractiveListItemRole = import('../types/InteractiveListMixinTypes.js').InteractiveListItemRole;
export type InteractiveListMixinType = import('../types/InteractiveListMixinTypes.js').InteractiveListMixin;
/**
 * Lightweight component supporting InteractiveListItemRole as a type.
 *
 * Supports:
 * - 1. menu item
 * <lion-item> Item label </lion-item>
 * - 2. sub menu
 * <lion-item>
 *   <button slot="invoker"> Item label </button>
 *   <lion-menu slot="subitems"> ... </lion-menu>
 * </lion-item>
 *
 * Sets the role property on the right element. For case 1, this would be the item itself,
 * for case 2 it would be the [slot=invoker].
 */
export declare class LionItem extends LitElement {
    /** @type {InteractiveListItemRole |''} */
    type: InteractiveListItemRole | '';
    _computedType: string | undefined;
    /** @type {any} */
    static get properties(): any;
    get _invokerNode(): HTMLElement | undefined;
    static styles: import("lit").CSSResult[];
    constructor();
    connectedCallback(): void;
    render(): import("lit-html").TemplateResult<1>;
}
export declare class LionMenuitem extends LionItem {
    connectedCallback(): void;
}
export declare const InteractiveListMixin: typeof import("../types/InteractiveListMixinTypes.js").InteractiveListMixinImplementation;
//# sourceMappingURL=InteractiveListMixin.d.ts.map
