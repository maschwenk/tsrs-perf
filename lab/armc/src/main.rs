fn main() {
    if std::env::var_os("LAB_PROBES").is_some() { std::hint::black_box([armc::probes::probe_get as usize,armc::probes::probe_kind as usize,armc::probes::probe_data_tag as usize,armc::probes::probe_parent as usize,armc::probes::probe_set_parent as usize,armc::probes::probe_payload as usize,armc::probes::probe_rare as usize,armc::probes::probe_list_len as usize,armc::probes::probe_list_first as usize,armc::probes::probe_flags as usize,armc::probes::probe_ident_symbol as usize,armc::probes::probe_union_len as usize,armc::probes::probe_new_token as usize]); }
    common::main_with("armc", armc::kernels::run);
}
