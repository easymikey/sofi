import { css, html } from 'lit';
import type { TemplateResult } from 'lit';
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
@customElement('ui-card')
export class UiCard extends UiElement {
  static styles = css`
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
  `;

  /** The title of the card. */
  @property() heading = '';
  /** A template rendered in the header; set from JavaScript only. */
  @property({ attribute: false }) header?: TemplateResult;

  render() {
    return html`${this.header}<div part="body"><slot></slot></div>
      <div part="footer"><slot name="footer"></slot></div>`;
  }
}
