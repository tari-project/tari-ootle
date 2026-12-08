//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{collections::HashSet, future::Future};

use tari_indexer_client::{
    rest_api_client::IndexerRestApiClient,
    types::{ListTemplateCatalogueRequest, ListTemplateCatalogueResponse, TemplateCatalogueItem},
};
use tari_template_lib_types::TemplateAddress;

use crate::cli::CommonArgs;

const CATALOGUE_PAGE_SIZE: u64 = 100;

pub async fn get_templates(cli: &CommonArgs) -> anyhow::Result<(TemplateAddress, TemplateAddress)> {
    let client = IndexerRestApiClient::connect(cli.indexer_url.clone())?;

    let tariswap = match cli.swap_template {
        Some(template_address) => template_address.as_template_address(),
        None => find_template(&client, "TariSwapPool").await?,
    };

    let faucet = match cli.faucet_template {
        Some(template_address) => template_address.as_template_address(),
        None => find_template(&client, "TestFaucet").await?,
    };

    log::info!("Faucet template: {}", faucet);
    log::info!("Tariswap template: {}", tariswap);

    Ok((faucet, tariswap))
}

async fn find_template(client: &IndexerRestApiClient, name: &str) -> anyhow::Result<TemplateAddress> {
    find_template_with(name, CATALOGUE_PAGE_SIZE, |after| async move {
        let ListTemplateCatalogueResponse { entries } = client
            .list_template_catalogue(ListTemplateCatalogueRequest {
                name_filter: Some(name.to_string()),
                limit: Some(CATALOGUE_PAGE_SIZE),
                after,
            })
            .await?;
        Ok(entries)
    })
    .await
}

async fn find_template_with<F, Fut>(name: &str, page_size: u64, mut fetch_page: F) -> anyhow::Result<TemplateAddress>
where
    F: FnMut(Option<TemplateAddress>) -> Fut,
    Fut: Future<Output = anyhow::Result<Vec<TemplateCatalogueItem>>>,
{
    let mut after = None;
    let mut seen_cursors = HashSet::new();
    loop {
        let entries = fetch_page(after).await?;
        let page_len = entries.len() as u64;
        let last_address = entries.last().map(|t| t.template_address);

        if let Some(found) = entries
            .into_iter()
            .find(|t| t.template_name.eq_ignore_ascii_case(name))
        {
            return Ok(found.template_address);
        }

        let Some(next_cursor) = last_address else {
            return Err(anyhow::anyhow!("{name} template not found"));
        };
        if page_len < page_size || !seen_cursors.insert(next_cursor) {
            return Err(anyhow::anyhow!("{name} template not found"));
        }
        after = Some(next_cursor);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tari_template_lib_types::{Hash32, crypto::RistrettoPublicKeyBytes};

    use super::*;

    fn catalogue_item(seed: u8, template_name: &str) -> TemplateCatalogueItem {
        TemplateCatalogueItem {
            template_address: TemplateAddress::from_array([seed; 32]),
            template_name: template_name.to_string(),
            author_public_key: RistrettoPublicKeyBytes::default(),
            binary_hash: Hash32::default(),
            at_epoch: 1,
            metadata_hash: None,
        }
    }

    #[tokio::test]
    async fn find_template_paginates_past_first_page() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = calls.clone();

        let found = find_template_with("TestFaucet", 2, move |after| {
            let calls_ref = calls_ref.clone();
            async move {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                let page = match after {
                    None => vec![catalogue_item(1, "TestFaucetV1"), catalogue_item(2, "TestFaucetV2")],
                    Some(addr) if addr == TemplateAddress::from_array([2; 32]) => {
                        vec![catalogue_item(3, "testfaucet")]
                    },
                    Some(other) => panic!("unexpected cursor: {other}"),
                };
                Ok(page)
            }
        })
        .await
        .unwrap();

        assert_eq!(found, TemplateAddress::from_array([3; 32]));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn find_template_stops_when_final_page_is_short() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = calls.clone();

        let err = find_template_with("TestFaucet", 2, move |_after| {
            let calls_ref = calls_ref.clone();
            async move {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                Ok(vec![catalogue_item(1, "TestFaucetV1")])
            }
        })
        .await
        .unwrap_err();

        assert!(err.to_string().contains("TestFaucet template not found"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn find_template_stops_on_stalled_cursor() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = calls.clone();

        let err = find_template_with("TariSwapPool", 2, move |_after| {
            let calls_ref = calls_ref.clone();
            async move {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                Ok(vec![
                    catalogue_item(1, "TariSwapPoolDemo"),
                    catalogue_item(2, "TariSwapPoolV2"),
                ])
            }
        })
        .await
        .unwrap_err();

        assert!(err.to_string().contains("TariSwapPool template not found"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
