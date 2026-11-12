var __decorate = (this && this.__decorate) || function (decorators, target, key, desc) {
    var c = arguments.length, r = c < 3 ? target : desc === null ? desc = Object.getOwnPropertyDescriptor(target, key) : desc, d;
    if (typeof Reflect === "object" && typeof Reflect.decorate === "function") r = Reflect.decorate(decorators, target, key, desc);
    else for (var i = decorators.length - 1; i >= 0; i--) if (d = decorators[i]) r = (c < 3 ? d(r) : c > 3 ? d(target, key, r) : d(target, key)) || r;
    return c > 3 && r && Object.defineProperty(target, key, r), r;
};
import { html } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import { UiElement } from './ui-base.js';
/**
 * A badge.
 *
 * @slot - The text of the badge.
 * @csspart label - The text wrapper.
 * @cssproperty --ui-badge-background - The background color.
 */
let UiBadge = class UiBadge extends UiElement {
    constructor() {
        super(...arguments);
        /** The size of the badge. */
        this.size = 'medium';
    }
    render() {
        return html `<span part="label"><slot></slot></span>`;
    }
};
__decorate([
    property({ reflect: true })
], UiBadge.prototype, "size", void 0);
UiBadge = __decorate([
    customElement('ui-badge')
], UiBadge);
export { UiBadge };
