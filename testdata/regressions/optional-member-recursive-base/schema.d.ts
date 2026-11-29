type Optional = { optional: true };
type IsOptional<T> = T extends Optional ? true : false;

interface Field<V> { value: V }
interface RecordField<V> extends Field<V extends Optional ? number : string> {
    optional?: true;
}
interface Choice<T> {
    optional: IsOptional<T> extends false ? true | undefined : true;
}
interface JsonValue extends Choice<RecordField<JsonValue>> {}
declare const jsonValue: JsonValue;
declare function acceptOptional(value: Optional): void;
