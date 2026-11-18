import { Align, Level } from './enums.js';
export * from './reexport.js';
export type Size = 'small' | 'medium' | 'large';
export type Loop = Back;
type Back = Loop;
export interface Box<T> { value: T; label?: string }
export type Choice<T> = T | 'auto';
export type Defaulted<T = 'on'> = T | 'auto';
export type Nested = ('a' | 'b') | 'auto';
export type UnionDefault<T = 'a' | 'b'> = T | 'auto';
