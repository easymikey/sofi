export type Size = 'small' | 'medium' | 'large';
export type Variant = 'primary' | 'secondary' | 'danger';
export interface PressDetail {
    count: number;
    shift: boolean;
}
export interface ListConfig {
    dense: boolean;
    columns: number;
}
