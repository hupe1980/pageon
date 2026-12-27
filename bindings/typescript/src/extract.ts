/** The types of an extraction schema, and of the records it gives. */

type Kind = "text" | "number" | "url" | "ref";

/** Where a value is: a selector, or an object. Without `css` it is the element of the record. */
export type Field =
  | string
  | {
      readonly css?: string;
      /** Read this attribute instead of the text. */
      readonly attr?: string;
      /** `ref` is the element's ref, ready for `tab.click()`. */
      readonly type?: Kind;
      /** Every match instead of the first. */
      readonly all?: boolean;
    }
  | { readonly css?: string; readonly items?: string; readonly fields: Fields };

export type Fields = { readonly [name: string]: Field };

/** With `items`, one record for each element it selects; without, one record of the page. */
export interface Schema {
  readonly items?: string;
  readonly fields: Fields;
}

type Scalar<F> = F extends { readonly type: "number" } ? number : string;

/** A nested schema with a selector of its own gives `null` when nothing matches it. */
type Missing<F> = F extends { readonly css: string } ? null : never;

type ValueOf<F> = F extends string
  ? string | null
  : F extends { readonly fields: infer N extends Fields }
    ? (F extends { readonly items: string } ? RecordOf<N>[] : RecordOf<N>) | Missing<F>
    : F extends { readonly all: true }
      ? Scalar<F>[]
      : Scalar<F> | null;

type RecordOf<F extends Fields> = { -readonly [K in keyof F]: ValueOf<F[K]> };

/** What `tab.extract(schema)` returns: the page may lack a value, so each may be `null`. */
export type Extracted<S extends Schema> = S extends { readonly items: string }
  ? RecordOf<S["fields"]>[]
  : RecordOf<S["fields"]>;
