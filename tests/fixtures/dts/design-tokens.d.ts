type Primitive = string | boolean | number | null | undefined;
type CssVariable = `var(--${string})`;
type MapLeafNodes<Obj, LeafType> = {
    [Prop in keyof Obj]: Obj[Prop] extends Primitive
        ? LeafType
        : Obj[Prop] extends Record<string | number, any>
            ? MapLeafNodes<Obj[Prop], LeafType>
            : never;
};
declare const palette: {
    primitive: {
        brand: { 100: null; 200: null };
        neutral: { 50: null };
    };
    surface: { primary: null };
    border: { subtle: null };
};
type ThemeTokens<Value = CssVariable> = MapLeafNodes<typeof palette, Value>;
type Leaves<T> = T extends object
    ? {
        [K in keyof T]: `${Exclude<K, symbol>}${Leaves<T[K]> extends never ? "" : `.${Leaves<T[K]>}`}`;
    }[keyof T]
    : never;
type Paths<T> = T extends object
    ? { [K in keyof T]: `${Exclude<K, symbol>}${"" | `.${Paths<T[K]>}`}` }[keyof T]
    : never;
type DeepPickPath<T, P extends string> = P extends `${infer Head}.${infer Tail}`
    ? Head extends keyof T
        ? { [K in Head]: DeepPickPath<T[K], Tail> }
        : never
    : P extends keyof T
        ? { [K in P]: T[K] }
        : never;
type DeepPickMapped<T, K> = {
    [P in keyof T as P extends K ? P : K extends `${Exclude<P, symbol>}.${string}` ? P : never]:
        P extends K
            ? T[P]
            : DeepPickMapped<T[P], K extends `${Exclude<P, symbol>}.${infer Rest}` ? Rest : never>
};
type Colors = Leaves<ThemeTokens>;
type PickTokensPath<T extends Paths<ThemeTokens>> = Leaves<DeepPickPath<ThemeTokens, T>>;
type PickTokensMapped<T extends Paths<ThemeTokens>> = Leaves<DeepPickMapped<ThemeTokens, T>>;
type TopPaths = Paths<ThemeTokens>;
