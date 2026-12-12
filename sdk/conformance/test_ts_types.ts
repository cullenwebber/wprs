import { host as tsHost, type PostMetaBatch } from "../ts/wprs";
import { host as jsHost, type PostMetaBatch as JsPostMetaBatch } from "../js/wprs";

const a: PostMetaBatch = tsHost.getPostMetaBatch([1, 2, 3], ["_price", "_sku"]);
const b: PostMetaBatch = tsHost.getPostMetaBatch([1, 2] as const);
const c: JsPostMetaBatch = jsHost.getPostMetaBatch([1, 2, 3], ["_price"]);
const d: JsPostMetaBatch = jsHost.getPostMetaBatch([1]);

const _priceA: string | undefined = a["1"]?.["_price"];
const _priceB: string | undefined = b["1"]?.["_sku"];
const _priceC: string | undefined = c["1"]?.["_price"];
const _priceD: string | undefined = d["1"]?.["_price"];
void _priceA;
void _priceB;
void _priceC;
void _priceD;
