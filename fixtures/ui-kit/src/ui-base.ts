import { LitElement } from 'lit';
import { property } from 'lit/decorators.js';

/** Base of every element of the kit: adds the `busy` attribute. */
export class UiElement extends LitElement {
  /** Whether the element waits for something. */
  @property({ type: Boolean, reflect: true }) busy = false;
}
