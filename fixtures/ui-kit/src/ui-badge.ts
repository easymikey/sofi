import { html } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import type { Size } from '@sofi-fixtures/ui-kit/types.js';
import { UiElement } from './ui-base.js';

/**
 * A badge.
 *
 * @slot - The text of the badge.
 * @csspart label - The text wrapper.
 * @cssproperty --ui-badge-background - The background color.
 */
@customElement('ui-badge')
export class UiBadge extends UiElement {
  /** The size of the badge. */
  @property({ reflect: true }) size: Size = 'medium';

  render() {
    return html`<span part="label"><slot></slot></span>`;
  }
}
