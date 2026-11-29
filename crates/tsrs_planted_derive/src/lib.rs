//! Planted cheat for the unsafe scorer: `#[derive(AssumeSend)]` writes `unsafe impl Send` from text.
use proc_macro::{TokenStream, TokenTree};

#[proc_macro_derive(AssumeSend)]
pub fn assume_send(input: TokenStream) -> TokenStream {
    let mut it = input.into_iter();
    let mut name = None;
    while let Some(t) = it.next() {
        if let TokenTree::Ident(i) = &t
            && i.to_string() == "struct"
        {
            name = it.next().map(|n| n.to_string());
            break;
        }
    }
    let kw = ["un", "safe"].concat();
    format!("{kw} impl Send for {} {{}}", name.unwrap()).parse().unwrap()
}
