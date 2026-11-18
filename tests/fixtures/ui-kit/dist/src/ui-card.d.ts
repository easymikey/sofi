import type { TemplateResult } from 'lit';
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
export declare class UiCard extends UiElement {
    static styles: import("lit").CSSResult;
    /** The title of the card. */
    heading: string;
    /** A template rendered in the header; set from JavaScript only. */
    header?: TemplateResult;
    render(): TemplateResult<1>;
}
