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
    static { this.styles = css `
    :host { display: inline-block; vertical-align: middle; }
    [part='label'] {
      display: inline-block;
      padding: 0.15em 0.7em;
      border-radius: 999px;
      background: var(--ui-badge-background, #e5e7eb);
      color: #111827;
      font-size: 0.875rem;
      line-height: 1.4;
    }
    :host([size='small']) [part='label'] { font-size: 0.75rem; padding: 0.1em 0.5em; }
    :host([size='large']) [part='label'] { font-size: 1.125rem; padding: 0.25em 0.9em; }
    :host([busy]) [part='label'] { animation: pulse 1.4s ease-in-out infinite; }
    @keyframes pulse { 50% { opacity: 0.55; } }
  `; }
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
