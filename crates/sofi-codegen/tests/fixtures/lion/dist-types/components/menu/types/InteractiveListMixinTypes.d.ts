import { Constructor } from '@open-wc/dedupe-mixin';
import { LitElement } from 'lit';
import { SlotHost } from '../../core/types/SlotMixinTypes.js';
import { DisabledHost } from '../../core/types/DisabledMixinTypes.js';
export type InteractiveListItemRole = 'menuitem' | 'menuitemcheckbox' | 'menuitemradio' | 'option' | 'treeitem' | 'radio' | 'checkbox';
export declare class InteractiveListHost extends LitElement {
    /**
     * When true, will synchronize activedescendant and selected element on
     * arrow key navigation.
     * This behavior can usually be seen on <select> on the Windows platform.
     * Note that this behavior cannot be used when `multiple` is true.
     * "Selection follows focus" is the ARIA APG term for this behaviour, see
     * https://www.w3.org/WAI/ARIA/apg/practices/keyboard-interface/ (the same property exists on
     * `ListboxMixin`).
     */
    selectionFollowsFocus: Boolean;
    /**
     * Whether arrow key navigation wraps around at the first/last item: the `wrap` modifier of the
     * [focusgroup](https://open-ui.org/components/focusgroup.explainer/) api.
     */
    wrap: Boolean;
    /**
     * The axis arrow keys navigate along, in the vocabulary of the
     * [focusgroup](https://open-ui.org/components/focusgroup.explainer/) api: `'block'`
     * (default: up/down) or `'inline'` (left/right). Informs screen reader and affects keyboard
     * navigation.
     */
    axis: 'inline' | 'block';
    /** Whether more than one item can be checked (the platform name in `<select multiple>`) */
    multiple: Boolean;
    /** Whether items that do not fit are moved into a 'more' menu (see MoreButtonMenuMixin) */
    itemWrap: Boolean;
    /**
     * When true, no option is selected on initial render (`checkedIndex` stays -1). Named the same as
     * on `ListboxMixin`; the platform calls the initial selectedness "default selected".
     */
    /** The item that currently has the active state */
    get activeItem(): HTMLElement;
    set activeItem(item: HTMLElement);
    /** Element members the mixin body uses on itself (restated: `this` is resolved through this host) */
    children: HTMLCollection;
    shadowRoot: ShadowRoot;
    childNodes: NodeListOf<ChildNode>;
    localName: string;
    disabled: boolean;
    hasNoDefaultSelected: boolean;
    singleOption: boolean;
    get checkedIndex(): number | number[];
    set checkedIndex(index: number | number[]);
    get activeIndex(): number;
    set activeIndex(index: number);
    get listItems(): HTMLElement[];
    setCheckedIndex(index: number): void;
    protected get _scrollTargetNode(): HTMLElement;
    protected get _invokerNode(): HTMLElement | null | undefined;
    protected set _invokerNode(invokerNode: HTMLElement | null | undefined);
    protected get _listNode(): HTMLElement;
    /** One of 'activedescendant', 'roving-tabindex', 'tabbable-disclosure' or 'none' */
    protected _activeMode: string;
    /** The role put on the list node: 'menu' | 'menubar' | 'listbox' | 'tree' | 'toolbar' */
    protected _listRole: string;
    protected _initListItems(newItems: Element[]): void;
    protected _syncCurrentPageWithLocationHref(location: Location): void;
    protected _getPreviousEnabledOption(currentIndex: number, offset?: number): number;
    protected _getNextEnabledOption(currentIndex: number, offset?: number): number;
    protected _onListKeyDown(ev: KeyboardEvent): void;
    protected _onListKeyUp(ev: KeyboardEvent): void;
    protected _onListClick(ev: MouseEvent): void;
}
export declare function InteractiveListMixinImplementation<T extends Constructor<LitElement>>(superclass: T): T & Constructor<InteractiveListHost> & Pick<typeof InteractiveListHost, keyof typeof InteractiveListHost> & Constructor<DisabledHost> & Pick<typeof DisabledHost, keyof typeof DisabledHost> & Constructor<SlotHost> & Pick<typeof SlotHost, keyof typeof SlotHost>;
export type InteractiveListMixin = typeof InteractiveListMixinImplementation;
//# sourceMappingURL=InteractiveListMixinTypes.d.ts.map
