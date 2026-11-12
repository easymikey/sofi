var __decorate = (this && this.__decorate) || function (decorators, target, key, desc) {
    var c = arguments.length, r = c < 3 ? target : desc === null ? desc = Object.getOwnPropertyDescriptor(target, key) : desc, d;
    if (typeof Reflect === "object" && typeof Reflect.decorate === "function") r = Reflect.decorate(decorators, target, key, desc);
    else for (var i = decorators.length - 1; i >= 0; i--) if (d = decorators[i]) r = (c < 3 ? d(r) : c > 3 ? d(target, key, r) : d(target, key)) || r;
    return c > 3 && r && Object.defineProperty(target, key, r), r;
};
import { css, html } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import { UiElement } from './ui-base.js';
/**
 * A list of items.
 *
 * @fires {CustomEvent<{ index: number }>} ui-select - Fired when an item is chosen.
 * @slot - Extra content after the items.
 * @csspart item - One item.
 */
let UiList = class UiList extends UiElement {
    constructor() {
        super(...arguments);
        /** The items to show. */
        this.items = [];
        /** How the list lays itself out. */
        this.config = { dense: false, columns: 1 };
        /** The chosen item; set from JavaScript only. */
        this.selected = -1;
    }
    static { this.styles = css `
    :host { display: block; border: 1px solid #d1d5db; border-radius: 0.5rem; overflow: hidden; }
    [part='item'] { padding: 0.5em 0.9em; border-bottom: 1px solid #e5e7eb; }
    [part='item']:hover { background: #f3f4f6; }
    [part='item'][aria-selected='true'] { background: #dbeafe; font-weight: 600; }
  `; }
    render() {
        return html `${this.items.map((item, index) => html `<div part="item" role="option" aria-selected=${index === this.selected}>${item}</div>`)}<slot></slot>`;
    }
};
__decorate([
    property({ type: Array })
], UiList.prototype, "items", void 0);
__decorate([
    property({ type: Object })
], UiList.prototype, "config", void 0);
__decorate([
    property({ attribute: false })
], UiList.prototype, "selected", void 0);
UiList = __decorate([
    customElement('ui-list')
], UiList);
export { UiList };
