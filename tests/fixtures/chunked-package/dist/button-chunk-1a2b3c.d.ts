type ButtonColor = 'brand' | 'dark' | 'neutral';
type ButtonAppearance = 'default' | 'outlined' | 'transparent';
type ButtonSize = 'xl' | 'l' | 'm' | 's' | 'xs';
type ButtonType = 'button' | 'submit' | 'reset';
declare class AcmeButton {
  color: ButtonColor;
  appearance: ButtonAppearance;
  size: ButtonSize;
  type: ButtonType;
}
export { ButtonType as a, ButtonSize as i, ButtonAppearance as n, ButtonColor as r, AcmeButton as t };
