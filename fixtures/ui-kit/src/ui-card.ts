import { html } from 'lit';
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
  /** The title of the card. */
  @property() heading = '';
  /** A template rendered in the header; set from JavaScript only. */
  @property({ attribute: false }) header?: TemplateResult;

  render() {
    return html`${this.header}<div part="body"><slot></slot></div>
      <div part="footer"><slot name="footer"></slot></div>`;
  }
}
