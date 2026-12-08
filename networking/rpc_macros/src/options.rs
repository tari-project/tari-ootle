//  Copyright 2020, The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::{
    Ident,
    Token,
    parse::{Parse, ParseBuffer},
};

#[derive(Debug)]
pub struct RpcTraitOptions {
    pub protocol_name: syn::LitStr,
    pub dep_module_name: TokenStream,
    pub client_struct: Option<Ident>,
    pub server_struct: Option<Ident>,
}
// Parses `= <value>` in `<name> = <value>` and returns value and span of name-value pair.
fn parse_value<T: Parse>(input: &ParseBuffer<'_>, name: &Ident) -> syn::Result<T> {
    if input.is_empty() {
        return Err(syn_error!(name, "expected `{0} = <identifier>`, found `{0}`", name));
    }
    let eq_token: Token![=] = input.parse()?;
    if input.is_empty() {
        let span = quote!(#name #eq_token);
        return Err(syn_error!(span, "expected `{0} = <identifier>`, found `{0} =`", name));
    }
    let value = input.parse()?;
    Ok(value)
}

impl Parse for RpcTraitOptions {
    fn parse(input: &ParseBuffer<'_>) -> Result<Self, syn::Error> {
        let mut protocol_name = None;
        let mut server_struct = None;
        let mut client_struct = None;
        let mut module_name = quote!(::tari_rpc_framework::__macro_reexports);

        while !input.is_empty() {
            let name: syn::Ident = input.parse()?;

            match name.to_string().as_str() {
                "protocol_name" => protocol_name = Some(parse_value(input, &name)?),
                "dep_module" => {
                    let path: syn::Path = parse_value(input, &name)?;
                    module_name = quote!(#path);
                },
                "server_struct" => {
                    server_struct = Some(parse_value::<Ident>(input, &name)?);
                },
                "client_struct" => {
                    client_struct = Some(parse_value::<Ident>(input, &name)?);
                },
                n => {
                    return Err(syn_error!(
                        name,
                        "expected `protocol_name`, `dep_module`, `server_struct` or `client_struct`, found `{}`",
                        n
                    ));
                },
            }

            if input.is_empty() {
                break;
            }

            let _: Token![,] = input.parse()?;
        }

        Ok(Self {
            protocol_name: protocol_name
                .ok_or_else(|| syn::Error::new(Span::call_site(), "protocol_name must be specified"))?,
            dep_module_name: module_name,
            client_struct: Some(
                client_struct.ok_or_else(|| syn::Error::new(Span::call_site(), "client_struct must be specified"))?,
            ),
            server_struct: Some(
                server_struct.ok_or_else(|| syn::Error::new(Span::call_site(), "server_struct must be specified"))?,
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dep_module_before_other_options_and_trailing_comma() {
        let opts: RpcTraitOptions = syn::parse2(quote!(
            protocol_name = "/test/1.0",
            dep_module = ::my_crate::rpc,
            server_struct = MyServer,
            client_struct = MyClient,
        ))
        .unwrap();
        assert_eq!(opts.dep_module_name.to_string(), quote!(::my_crate::rpc).to_string());
        assert_eq!(opts.server_struct.unwrap(), "MyServer");
        assert_eq!(opts.client_struct.unwrap(), "MyClient");
    }

    #[test]
    fn dep_module_last_with_trailing_comma() {
        let opts: RpcTraitOptions = syn::parse2(quote!(
            protocol_name = "/test/1.0",
            server_struct = MyServer,
            client_struct = MyClient,
            dep_module = my_mod::reexports,
        ))
        .unwrap();
        assert_eq!(opts.dep_module_name.to_string(), quote!(my_mod::reexports).to_string());
    }

    #[test]
    fn missing_server_or_client_struct_returns_syn_error() {
        let missing_server = syn::parse2::<RpcTraitOptions>(quote!(
            protocol_name = "/test/1.0",
            client_struct = MyClient
        ));
        assert!(missing_server.is_err());

        let missing_client = syn::parse2::<RpcTraitOptions>(quote!(
            protocol_name = "/test/1.0",
            server_struct = MyServer
        ));
        assert!(missing_client.is_err());
    }

    #[test]
    fn empty_or_non_ident_struct_value_returns_syn_error() {
        let empty_server = syn::parse2::<RpcTraitOptions>(quote!(
            protocol_name = "/test/1.0",
            server_struct = ,
            client_struct = MyClient
        ));
        assert!(empty_server.is_err());

        let non_ident_server = syn::parse2::<RpcTraitOptions>(quote!(
            protocol_name = "/test/1.0",
            server_struct = 123,
            client_struct = MyClient
        ));
        assert!(non_ident_server.is_err());
    }
}
