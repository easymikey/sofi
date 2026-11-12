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
 * A card.
 *
 * @slot - The body.
 * @slot footer - Content below the body.
 * @csspart body - The body wrapper.
 * @csspart footer - The footer wrapper.
 * @cssproperty [--ui-card-padding=1rem] - The inner spacing.
 */
let UiCard = class UiCard extends UiElement {
    constructor() {
        super(...arguments);
        /** The title of the card. */
        this.heading = '';
    }
    static { this.styles = css `
    :host {
      display: block;
      border: 1px solid #d1d5db;
      border-radius: 0.75rem;
      margin: 0.75rem 0;
      overflow: hidden;
    }
    [part='body'] { padding: var(--ui-card-padding, 1rem); }
    [part='footer'] {
      padding: var(--ui-card-padding, 1rem);
      border-top: 1px solid #e5e7eb;
      background: #f9fafb;
    }
  `; }
    render() {
        return html `${this.header}<div part="body"><slot></slot></div>
      <div part="footer"><slot name="footer"></slot></div>`;
    }
};
__decorate([
    property()
], UiCard.prototype, "heading", void 0);
__decorate([
    property({ attribute: false })
], UiCard.prototype, "header", void 0);
UiCard = __decorate([
    customElement('ui-card')
], UiCard);
export { UiCard };
