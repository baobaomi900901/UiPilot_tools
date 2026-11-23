//! Immutable URL components for package-side classification. Host effects
//! independently validate the original action text and current permission.
use rquickjs::{Ctx, Function};
use url::Url;

pub(super) fn install(ctx: &Ctx<'_>) -> rquickjs::Result<()> {
    let parse = Function::new(ctx.clone(), |input: String, base: Option<String>| {
        const MAX_INPUT: usize = 256 * 1024;
        if input.len() > MAX_INPUT || base.as_ref().is_some_and(|s| s.len() > MAX_INPUT) {
            return None;
        }
        let base = match base {
            Some(base) => Some(Url::parse(&base).ok()?),
            None => None,
        };
        let parsed = Url::options().base_url(base.as_ref()).parse(&input).ok()?;
        let hostname = parsed.host_str().unwrap_or_default();
        let port = parsed.port().map(|p| p.to_string()).unwrap_or_default();
        let host = if port.is_empty() {
            hostname.to_owned()
        } else {
            format!("{hostname}:{port}")
        };
        Some(serde_json::json!({
            "href":parsed.as_str(),"origin":parsed.origin().ascii_serialization(),
            "protocol":format!("{}:",parsed.scheme()),"host":host,"hostname":hostname,"port":port,
            "username":parsed.username(),"password":parsed.password().unwrap_or_default(),"pathname":parsed.path(),
            "search":parsed.query().filter(|s|!s.is_empty()).map(|s|format!("?{s}")).unwrap_or_default(),
            "hash":parsed.fragment().filter(|s|!s.is_empty()).map(|s|format!("#{s}")).unwrap_or_default()
        }).to_string())
    })?;
    let install:Function=ctx.eval(r#"(parse => {
        const records=new WeakMap(), decode=JSON.parse, toString=String;
        class URL {
            constructor(input,base) {
                if (!arguments.length) throw new TypeError('URL input required');
                const result=parse(toString(input),base===undefined?undefined:toString(base));
                if (typeof result!=='string') throw new TypeError('Invalid URL');
                records.set(this,decode(result));
            }
            toString(){return this.href}
            toJSON(){return this.href}
        }
        for (const key of ['href','origin','protocol','host','hostname','port','username','password','pathname','search','hash'])
            Object.defineProperty(URL.prototype,key,{get(){return records.get(this)[key]},enumerable:true,configurable:true});
        Object.defineProperty(globalThis,'URL',{value:URL,writable:true,configurable:true});
    })"#)?;
    install.call::<_, ()>((parse,))
}
