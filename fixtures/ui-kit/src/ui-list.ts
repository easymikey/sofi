import { html } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import type { ListConfig } from './types.js';
import { UiElement } from './ui-base.js';

/**
 * A list of items.
 *
 * @fires {CustomEvent<{ index: number }>} ui-select - Fired when an item is chosen.
 * @slot - Extra content after the items.
 * @csspart item - One item.
 */
@customElement('ui-list')
export class UiList extends UiElement {
  /** The items to show. */
  @property({ type: Array }) items: string[] = [];
  /** How the list lays itself out. */
  @property({ type: Object }) config: ListConfig = { dense: false, columns: 1 };
  /** The chosen item; set from JavaScript only. */
  @property({ attribute: false }) selected = -1;

  render() {
    return html`${this.items.map((item) => html`<div part="item">${item}</div>`)}<slot></slot>`;
  }
}
