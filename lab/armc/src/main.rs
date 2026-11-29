fn main() {
    if std::env::var_os("LAB_PROBES").is_some() { std::hint::black_box([armc::probes::probe_get as *const () as usize,armc::probes::probe_kind as *const () as usize,armc::probes::probe_data_tag as *const () as usize,armc::probes::probe_parent as *const () as usize,armc::probes::probe_set_parent as *const () as usize,armc::probes::probe_payload as *const () as usize,armc::probes::probe_rare as *const () as usize,armc::probes::probe_list_len as *const () as usize,armc::probes::probe_list_first as *const () as usize,armc::probes::probe_flags as *const () as usize,armc::probes::probe_ident_symbol as *const () as usize,armc::probes::probe_union_len as *const () as usize,armc::probes::probe_new_token as *const () as usize]); }
    common::main_with("armc", armc::kernels::run);
}
