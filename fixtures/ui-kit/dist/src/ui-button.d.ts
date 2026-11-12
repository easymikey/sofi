import type { Variant } from './types.js';
import { UiElement } from './ui-base.js';
/**
 * A button.
 *
 * @fires {CustomEvent<PressDetail>} ui-press - Fired when the button is pressed.
 * @slot - The label.
 * @slot icon - An icon before the label.
 * @csspart base - The native button.
 * @cssproperty --ui-button-color - The text color.
 */
export declare class UiButton extends UiElement {
    static styles: import("lit").CSSResult;
    /** The text for assistive technology. */
    label: string;
    /** How often the button was pressed. */
    count: number;
    /** Whether the button ignores presses. */
    disabled: boolean;
    /** The look of the button. */
    tone: 'neutral' | 'accent';
    /** The role of the button. */
    variant: Variant;
    private press;
    render(): import("lit-html").TemplateResult<1>;
}
