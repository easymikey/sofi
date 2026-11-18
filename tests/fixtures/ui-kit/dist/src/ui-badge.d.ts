import type { Size } from '@sofi-fixtures/ui-kit/types.js';
import { UiElement } from './ui-base.js';
/**
 * A badge.
 *
 * @slot - The text of the badge.
 * @csspart label - The text wrapper.
 * @cssproperty --ui-badge-background - The background color.
 */
export declare class UiBadge extends UiElement {
    static styles: import("lit").CSSResult;
    /** The size of the badge. */
    size: Size;
    render(): import("lit-html").TemplateResult<1>;
}
