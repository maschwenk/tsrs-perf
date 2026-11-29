fn main() {
    if std::env::var_os("LAB_PROBES").is_some() { std::hint::black_box([arma::probes::probe_get as usize,arma::probes::probe_kind as usize,arma::probes::probe_data_tag as usize,arma::probes::probe_parent as usize,arma::probes::probe_set_parent as usize,arma::probes::probe_payload as usize,arma::probes::probe_rare as usize,arma::probes::probe_list_len as usize,arma::probes::probe_list_first as usize,arma::probes::probe_flags as usize,arma::probes::probe_ident_symbol as usize,arma::probes::probe_union_len as usize,arma::probes::probe_new_token as usize]); }
    common::main_with("arma", arma::kernels::run);
}
